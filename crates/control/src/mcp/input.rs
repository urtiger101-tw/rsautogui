//! Capture-bound pointer input and bounded Unicode text batches.
use crate::cli::{active, capture_region};
use autogui::{AutoGui, Display, Error, MouseButton, Point, Rect, Result, Screenshot, Window};
use std::time::{Duration, Instant};

/// Single-use proof of what the agent observed. A window capture binds a
/// target (and optional display); a display capture has no target and binds
/// only its display, with bounds equal to the captured region.
pub(super) struct CaptureProof {
    pub id: String,
    pub target: Option<String>,
    pub display: Option<String>,
    /// Window proofs: the target's visible frame ([`visible_bounds`]).
    /// Display proofs: the captured region.
    pub bounds: Rect,
    /// The captured desktop region: `bounds` clipped to the display.
    pub region: Rect,
    /// Full-resolution pixels of `region`, used for the pre-input patch check.
    pub frame: Screenshot,
    /// Size of the PNG the agent received; smaller than `region` when the
    /// capture was downscaled with `max_width`. Pointer coordinates use it.
    pub image: (i32, i32),
    pub taken: Instant,
}

/// Maps one image axis to the captured region: the centre of image pixel `v`
/// lands in region pixel `floor((v + 0.5) * desktop / image)`, so an
/// unscaled capture maps 1:1 and every image pixel stays inside the region.
pub(super) fn scale_axis(v: i32, image: i32, desktop: i32) -> i32 {
    if image == desktop || image <= 0 {
        return v;
    }
    let mapped = (2 * i64::from(v) + 1) * i64::from(desktop) / (2 * i64::from(image));
    i32::try_from(mapped).unwrap_or(i32::MAX)
}

impl CaptureProof {
    fn fresh(&self) -> Result<()> {
        if self.taken.elapsed() >= Duration::from_secs(60) {
            return Err(Error::InvalidArgument("capture expired; capture again"));
        }
        Ok(())
    }

    /// Maps an image-relative point to desktop pixels. Exactly one of target
    /// (window proof) or display (display_capture proof) must be supplied.
    pub fn point(
        &self,
        target: Option<&str>,
        display: Option<&str>,
        id: &str,
        x: i32,
        y: i32,
    ) -> Result<Point> {
        let bound = match (self.target.as_deref(), target, display) {
            (_, Some(_), Some(_)) | (_, None, None) => {
                return Err(Error::InvalidArgument(
                    "supply exactly one of target (window capture) or display (display_capture)",
                ));
            }
            (Some(own), Some(target), None) => own == target,
            (None, None, Some(display)) => self.display.as_deref() == Some(display),
            _ => false,
        };
        if !bound || self.id != id {
            return Err(Error::InvalidArgument(
                "capture does not match target/display/id; capture again",
            ));
        }
        self.fresh()?;
        let (image_width, image_height) = self.image;
        if !Rect::new(0, 0, image_width, image_height).contains(x, y) {
            return Err(Error::InvalidArgument(
                "point must be inside the captured image",
            ));
        }
        let x = self
            .region
            .left
            .checked_add(scale_axis(x, image_width, self.region.width));
        let y = self
            .region
            .top
            .checked_add(scale_axis(y, image_height, self.region.height));
        match (x, y) {
            (Some(x), Some(y)) if self.bounds.contains(x, y) => Ok(Point::new(x, y)),
            _ => Err(Error::InvalidArgument(
                "point outside captured window or coordinate overflow",
            )),
        }
    }

    pub fn patch(&self, point: Point) -> Result<(Rect, Screenshot)> {
        let x = point.x - self.region.left;
        let y = point.y - self.region.top;
        let left = (x - 16).max(0);
        let top = (y - 16).max(0);
        let right = (i64::from(x) + 16).min(i64::from(self.region.width)) as i32;
        let bottom = (i64::from(y) + 16).min(i64::from(self.region.height)) as i32;
        let local = Rect::new(left, top, right - left, bottom - top);
        let frame = self.frame.region(local)?;
        Ok((
            Rect::new(
                self.region.left + left,
                self.region.top + top,
                local.width,
                local.height,
            ),
            frame,
        ))
    }

    pub fn verify(
        &self,
        gui: &mut AutoGui,
        window: Option<&Window>,
        display: Option<&Display>,
        point: Point,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        check()?;
        self.fresh()?;
        if let Some(display) = display {
            display.validate()?;
        }
        // Display-level proofs have no window; foreground/geometry checks apply
        // only to window proofs. Freshness, display and pixels apply to both.
        if let Some(window) = window {
            active(window)?;
            if visible_geometry(gui, window, display)? != (self.bounds, self.region) {
                return Err(Error::InvalidArgument(
                    "window/display geometry changed; capture again",
                ));
            }
        }
        let (region, expected) = self.patch(point)?;
        if capture_region(gui, display, region)? != expected {
            return Err(Error::InvalidArgument(
                "pixels or hover changed; cursor may be positioned; capture again before retrying",
            ));
        }
        check()?;
        self.fresh()?;
        if let Some(window) = window {
            active(window)?;
            if visible_bounds(window)? != self.bounds {
                return Err(Error::InvalidArgument(
                    "window moved before input; capture again",
                ));
            }
            // The hit test ui_click uses: input at `point` must reach the
            // target (or a popup of its own), not a window in front of it.
            require_shown(window, &[point], COVERED_INPUT)?;
        }
        if let Some(display) = display {
            display.validate()?;
        }
        Ok(())
    }
}

/// `capture` refused: part of the region would show another window.
pub(super) const COVERED_CAPTURE: &str = "another window covers the target window; bring it to the front, or use display_capture deliberately";
/// Pointer input refused at commit time: the point belongs to another window.
pub(super) const COVERED_INPUT: &str =
    "another window covers the input point; bring the target to the front, then capture again";

/// Sample points per axis that a window capture hit-tests.
const COVER_GRID: i64 = 7;
/// Distance of the outer sample rows and columns from the region's edges
/// (less on short axes): clear of a neighbour's invisible resize border
/// (7 px at 100% DPI, 11 px at 150%) and of an auto-hide taskbar's strip.
const COVER_INSET: i64 = 24;

/// The top-level window hit-tested at a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RootAt {
    pub hwnd: isize,
    /// End of its owner chain (`GA_ROOTOWNER`); itself when unowned.
    pub root_owner: isize,
    /// Its UI thread.
    pub thread: u32,
    /// A classic popup menu window (class `#32768`).
    pub menu: bool,
}

/// Whether the window hit-tested at a point shows the target's own content:
/// the target, a window it owns (dialog, tooltip, dropdown), or a popup menu
/// of the target's UI thread. Anything else covers the target, including
/// another window of the same process; no window at all counts as covered.
/// Hidden, cloaked and click-through windows (AutoGui's notice and marker)
/// are skipped by the hit test itself and so never cover.
pub(super) fn shows_target(root: Option<RootAt>, target: isize, target_thread: u32) -> bool {
    root.is_some_and(|r| {
        r.hwnd == target
            || r.root_owner == target
            || (r.menu && target_thread != 0 && r.thread == target_thread)
    })
}

/// Up to [`COVER_GRID`] distinct, evenly spaced coordinates of one axis,
/// from [`COVER_INSET`] px inside one edge to the same inside the other.
fn sample_axis(start: i32, len: i32) -> Vec<i32> {
    let len = i64::from(len.max(1));
    let inset = COVER_INSET.min((len - 1) / 2);
    let low = i64::from(start) + inset;
    let high = i64::from(start) + len - 1 - inset;
    let mut axis: Vec<i32> = (0..COVER_GRID)
        .map(|i| low + (high - low) * i / (COVER_GRID - 1))
        .filter_map(|v| i32::try_from(v).ok())
        .collect();
    axis.dedup();
    axis
}

/// The grid of desktop points a window capture hit-tests inside `region`.
pub(super) fn sample_points(region: Rect) -> Vec<Point> {
    let xs = sample_axis(region.left, region.width);
    sample_axis(region.top, region.height)
        .into_iter()
        .flat_map(|y| xs.iter().map(move |&x| Point::new(x, y)))
        .collect()
}

/// The first of `points` whose hit-tested window does not show the target.
pub(super) fn first_covered(
    points: &[Point],
    target: isize,
    target_thread: u32,
    mut root_at: impl FnMut(Point) -> Option<RootAt>,
) -> Option<Point> {
    points
        .iter()
        .copied()
        .find(|&p| !shows_target(root_at(p), target, target_thread))
}

/// Refuses with `PermissionDenied(message)` when any of `points` (desktop
/// physical pixels) hit-tests to a window that does not show `window`.
pub(super) fn require_shown(
    window: &Window,
    points: &[Point],
    message: &'static str,
) -> Result<()> {
    let target = window.hwnd();
    let thread = win::window_thread(target);
    match first_covered(points, target, thread, |p| win::root_at(p, target)) {
        None => Ok(()),
        Some(_) => Err(Error::PermissionDenied(message)),
    }
}

/// The visible frame: DWM's extended frame bounds when they are non-empty
/// and inside `rect` (GetWindowRect), else `rect`. GetWindowRect includes
/// the invisible resize borders (and, maximized, a strip past the monitor),
/// where the windows behind show through.
pub(super) fn visible_frame(frame: Option<Rect>, rect: Rect) -> Rect {
    match frame {
        Some(f) if f.width > 0 && f.height > 0 && rect.intersect(&f) == Some(f) => f,
        _ => rect,
    }
}

/// `window`'s visible frame in desktop physical pixels ([`visible_frame`]).
/// `Window::box_rect` keeps GetWindowRect for every other caller.
pub(super) fn visible_bounds(window: &Window) -> Result<Rect> {
    let rect = window.box_rect()?;
    Ok(visible_frame(win::frame_bounds(window.hwnd()), rect))
}

/// A window capture's geometry: the visible frame and its part on `display`
/// (default: the primary screen), which is the captured region.
pub(super) fn visible_geometry(
    gui: &AutoGui,
    window: &Window,
    display: Option<&Display>,
) -> Result<(Rect, Rect)> {
    let bounds = visible_bounds(window)?;
    let screen = if let Some(display) = display {
        display.validate()?;
        display.bounds()
    } else {
        let size = gui.size()?;
        Rect::new(0, 0, size.width, size.height)
    };
    let region = bounds.intersect(&screen).ok_or(Error::InvalidArgument(
        "target window is outside the selected display (default: primary)",
    ))?;
    Ok((bounds, region))
}

#[cfg(windows)]
mod win {
    use super::{Point, Rect, RootAt};
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GA_ROOTOWNER, GetAncestor, GetClassNameW, GetWindowThreadProcessId,
    };

    /// The UI thread of `hwnd`, or 0 when the handle is gone.
    pub(super) fn window_thread(hwnd: isize) -> u32 {
        // SAFETY: GetWindowThreadProcessId takes the HWND by value, accepts a
        // null process-id pointer and returns 0 for invalid handles.
        unsafe { GetWindowThreadProcessId(hwnd as HWND, std::ptr::null_mut()) }
    }

    /// The top-level window hit-tested at `point`; owner, thread and class
    /// are read only when it is not `target`.
    pub(super) fn root_at(point: Point, target: isize) -> Option<RootAt> {
        let hwnd = crate::commands::ui::root_window_at(point)?;
        if hwnd == target {
            return Some(RootAt {
                hwnd,
                root_owner: hwnd,
                thread: 0,
                menu: false,
            });
        }
        let handle = hwnd as HWND;
        let mut class = [0u16; 8];
        // SAFETY: all three are queries on a handle value that fail cleanly
        // (null or 0) if the window has gone; `class` is a live buffer of
        // exactly `class.len()` u16s and GetClassNameW writes at most that
        // many, including the terminator.
        let (root_owner, thread, len) = unsafe {
            (
                GetAncestor(handle, GA_ROOTOWNER),
                GetWindowThreadProcessId(handle, std::ptr::null_mut()),
                GetClassNameW(handle, class.as_mut_ptr(), class.len() as i32),
            )
        };
        let name = usize::try_from(len).map_or(&class[..0], |n| &class[..n.min(class.len())]);
        Some(RootAt {
            hwnd,
            root_owner: root_owner as isize,
            thread,
            menu: name.iter().copied().eq("#32768".encode_utf16()),
        })
    }

    /// DWMWA_EXTENDED_FRAME_BOUNDS (always physical pixels), if DWM has them.
    pub(super) fn frame_bounds(hwnd: isize) -> Option<Rect> {
        let mut rect = RECT::default();
        // SAFETY: `rect` is a live, writable RECT and the size passed is
        // exactly its size, as DWMWA_EXTENDED_FRAME_BOUNDS requires; the call
        // fails cleanly (non-zero HRESULT) for invalid handles.
        let hr = unsafe {
            DwmGetWindowAttribute(
                hwnd as HWND,
                DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                (&mut rect as *mut RECT).cast(),
                std::mem::size_of::<RECT>() as u32,
            )
        };
        (hr == 0).then(|| {
            Rect::new(
                rect.left,
                rect.top,
                rect.right.saturating_sub(rect.left),
                rect.bottom.saturating_sub(rect.top),
            )
        })
    }
}

#[cfg(not(windows))]
mod win {
    use super::{Point, Rect, RootAt};

    pub(super) fn window_thread(_: isize) -> u32 {
        0
    }
    pub(super) fn root_at(_: Point, _: isize) -> Option<RootAt> {
        None
    }
    pub(super) fn frame_bounds(_: isize) -> Option<Rect> {
        None
    }
}

/// Parses the optional pointer button name; default left.
pub(super) fn button(name: Option<&str>) -> Result<MouseButton> {
    match name.unwrap_or("left") {
        "left" => Ok(MouseButton::Left),
        "right" => Ok(MouseButton::Right),
        "middle" => Ok(MouseButton::Middle),
        _ => Err(Error::InvalidArgument(
            "button must be left, right or middle",
        )),
    }
}

/// Intermediate cursor positions for a stepped drag on an explicit display,
/// ending exactly at `to`. Points lie on the segment, so they stay inside any
/// rectangle containing both endpoints.
pub(super) fn drag_path(from: Point, to: Point, steps: i32) -> Vec<Point> {
    let steps = steps.max(1);
    (1..=steps)
        .map(|i| {
            let lerp = |a: i32, b: i32| {
                (i64::from(a) + (i64::from(b) - i64::from(a)) * i64::from(i) / i64::from(steps))
                    as i32
            };
            Point::new(lerp(from.x, to.x), lerp(from.y, to.y))
        })
        .collect()
}

/// Per-segment durations for a stepped path on an explicit display: `total`
/// split in proportion to each segment's Euclidean length, or equally when
/// every segment has zero length. Mirrors `AutoGui::drag_path`'s split.
pub(super) fn path_durations(points: &[Point], total: Duration) -> Vec<Duration> {
    let lengths: Vec<f64> = points
        .windows(2)
        .map(|w| {
            let dx = f64::from(w[1].x) - f64::from(w[0].x);
            let dy = f64::from(w[1].y) - f64::from(w[0].y);
            dx.hypot(dy)
        })
        .collect();
    let sum: f64 = lengths.iter().sum();
    if sum <= 0.0 {
        return vec![total.div_f64(lengths.len().max(1) as f64); lengths.len()];
    }
    lengths.iter().map(|len| total.mul_f64(len / sum)).collect()
}

/// Longest single sleep inside [`sleep_sliced`].
const SLEEP_SLICE: Duration = Duration::from_millis(16);

/// Sleeps `duration` in slices of at most 16 ms, calling `poll` (typically
/// cancellation plus the corner fail-safe) before each slice and once at the
/// end; returns the first error at once. For waits while a button is held.
pub(super) fn sleep_sliced(duration: Duration, mut poll: impl FnMut() -> Result<()>) -> Result<()> {
    let start = Instant::now();
    loop {
        poll()?;
        let left = duration.saturating_sub(start.elapsed());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(SLEEP_SLICE));
    }
}

pub(super) fn type_chunks(text: &str, mut send: impl FnMut(&str) -> Result<()>) -> Result<()> {
    let mut remaining = text;
    while !remaining.is_empty() {
        let end = remaining
            .char_indices()
            .nth(32)
            .map_or(remaining.len(), |(i, _)| i);
        send(&remaining[..end])?;
        remaining = &remaining[end..];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use autogui::Rgb;

    #[test]
    fn path_durations_split_by_length_and_fall_back_to_equal() {
        let pts = [Point::new(0, 0), Point::new(30, 40), Point::new(30, 60)];
        let parts = path_durations(&pts, Duration::from_millis(700));
        assert_eq!(
            parts,
            [Duration::from_millis(500), Duration::from_millis(200)]
        );
        let still = [Point::new(3, 3), Point::new(3, 3), Point::new(3, 3)];
        assert_eq!(
            path_durations(&still, Duration::from_millis(600)),
            [Duration::from_millis(300), Duration::from_millis(300)]
        );
    }

    fn proof() -> CaptureProof {
        CaptureProof {
            id: "c1".into(),
            target: Some("w1-0".into()),
            display: None,
            bounds: Rect::new(-100, 50, 100, 80),
            region: Rect::new(-100, 50, 100, 80),
            frame: Screenshot::solid(100, 80, Rgb::new(1, 2, 3)),
            image: (100, 80),
            taken: Instant::now(),
        }
    }

    #[test]
    fn capture_binding_expiry_and_half_open_coordinates() {
        let mut p = proof();
        let w = Some("w1-0");
        assert_eq!(p.point(w, None, "c1", 0, 0).unwrap(), Point::new(-100, 50));
        assert_eq!(p.point(w, None, "c1", 99, 79).unwrap(), Point::new(-1, 129));
        for (target, id, x, y) in [
            ("w2-0", "c1", 1, 1),
            ("w1-0", "c0", 1, 1),
            ("w1-0", "c1", -1, 0),
            ("w1-0", "c1", 100, 0),
            ("w1-0", "c1", 0, 80),
        ] {
            assert!(matches!(
                p.point(Some(target), None, id, x, y),
                Err(Error::InvalidArgument(_))
            ));
        }
        p.taken = Instant::now() - Duration::from_secs(61);
        assert!(matches!(
            p.point(w, None, "c1", 1, 1),
            Err(Error::InvalidArgument(_))
        ));
        p.taken = Instant::now();
        p.region.left = i32::MAX - 1;
        assert!(matches!(
            p.point(w, None, "c1", 2, 1),
            Err(Error::InvalidArgument(_))
        ));
    }

    fn display_proof() -> CaptureProof {
        CaptureProof {
            id: "c2".into(),
            target: None,
            display: Some("d1-0".into()),
            bounds: Rect::new(1920, -200, 300, 200),
            region: Rect::new(1920, -200, 300, 200),
            frame: Screenshot::solid(300, 200, Rgb::new(1, 2, 3)),
            image: (300, 200),
            taken: Instant::now(),
        }
    }

    #[test]
    fn downscaled_proof_maps_image_pixels_into_the_region() {
        // A 300x200 region returned as a 100x67 image (max_width 100).
        let mut d = display_proof();
        d.image = (100, 67);
        let at = |x, y| d.point(None, Some("d1-0"), "c2", x, y);
        assert_eq!(at(0, 0).unwrap(), Point::new(1921, -199));
        assert_eq!(at(50, 33).unwrap(), Point::new(2071, -100));
        assert_eq!(at(99, 66).unwrap(), Point::new(2218, -2));
        for (x, y) in [(100, 0), (0, 67), (-1, 0), (299, 199)] {
            assert!(matches!(at(x, y), Err(Error::InvalidArgument(_))));
        }
        for v in 0..100 {
            let mapped = scale_axis(v, 100, 300);
            assert!((0..300).contains(&mapped));
            assert!(mapped >= scale_axis(v.saturating_sub(1), 100, 300));
        }
        assert_eq!(scale_axis(7, 300, 300), 7);
    }

    #[test]
    fn display_proof_binds_display_and_rejects_target_mixups() {
        let d = display_proof();
        assert_eq!(
            d.point(None, Some("d1-0"), "c2", 0, 0).unwrap(),
            Point::new(1920, -200)
        );
        assert_eq!(
            d.point(None, Some("d1-0"), "c2", 299, 199).unwrap(),
            Point::new(2219, -1)
        );
        for (target, display) in [
            (None, Some("d1-1")),         // mismatched display key
            (None, Some("d2-0")),         // stale generation
            (Some("w1-0"), None),         // target-less proof used with a target
            (Some("w1-0"), Some("d1-0")), // both supplied
            (None, None),                 // neither supplied
        ] {
            assert!(matches!(
                d.point(target, display, "c2", 1, 1),
                Err(Error::InvalidArgument(_))
            ));
        }
        assert!(d.point(None, Some("d1-0"), "c2", 300, 0).is_err());
        let w = proof();
        for (target, display) in [
            (None, Some("d1-0")),         // targeted proof used target-less
            (Some("w1-0"), Some("d1-0")), // both
            (None, None),
        ] {
            assert!(matches!(
                w.point(target, display, "c1", 1, 1),
                Err(Error::InvalidArgument(_))
            ));
        }
        let mut expired = display_proof();
        expired.taken = Instant::now() - Duration::from_secs(61);
        assert!(expired.point(None, Some("d1-0"), "c2", 1, 1).is_err());
        let point = d.point(None, Some("d1-0"), "c2", 150, 100).unwrap();
        let (region, patch) = d.patch(point).unwrap();
        assert_eq!((region.width, region.height), (32, 32));
        assert_eq!(patch.width, 32);
    }

    #[test]
    fn drag_endpoints_map_through_the_same_proof() {
        let p = proof();
        let w = Some("w1-0");
        let start = p.point(w, None, "c1", 10, 20).unwrap();
        let end = p.point(w, None, "c1", 90, 70).unwrap();
        assert_eq!((start, end), (Point::new(-90, 70), Point::new(-10, 120)));
        assert!(p.point(w, None, "c1", 100, 70).is_err());
        assert!(p.point(w, None, "c1", 90, -1).is_err());
        let path = drag_path(start, end, 3);
        assert_eq!(path.len(), 3);
        assert_eq!(path.last(), Some(&end));
        assert!(path.iter().all(|q| p.bounds.contains(q.x, q.y)));
        assert_eq!(drag_path(start, end, 0), vec![end]);
    }

    #[test]
    fn sample_grid_stays_inside_the_region_and_clear_of_its_edges() {
        let region = Rect::new(-1000, 50, 1000, 601);
        let points = sample_points(region);
        assert_eq!(points.len(), 49);
        assert!(points.iter().all(|p| region.contains(p.x, p.y)));
        let xs: Vec<i32> = points.iter().map(|p| p.x).collect();
        let ys: Vec<i32> = points.iter().map(|p| p.y).collect();
        assert_eq!(xs.iter().min(), Some(&-976));
        assert_eq!(xs.iter().max(), Some(&-25));
        assert_eq!(ys.iter().min(), Some(&74));
        assert_eq!(ys.iter().max(), Some(&626));
        // The centre row and column are sampled.
        assert!(points.contains(&Point::new(-501, 350)));
        // Short axes keep fewer, distinct points that are still inside.
        for (width, height, count) in [(1, 1, 1), (2, 1, 2), (10, 3, 2), (40, 33, 2), (60, 100, 49)]
        {
            let region = Rect::new(5, 7, width, height);
            let points = sample_points(region);
            assert_eq!(points.len(), count, "{width}x{height}");
            assert!(points.iter().all(|p| region.contains(p.x, p.y)));
            let mut unique = points.clone();
            unique.dedup();
            assert_eq!(unique, points);
        }
    }

    const TARGET: isize = 0x1000;
    const TARGET_THREAD: u32 = 77;

    fn root(hwnd: isize, root_owner: isize, thread: u32, menu: bool) -> Option<RootAt> {
        Some(RootAt {
            hwnd,
            root_owner,
            thread,
            menu,
        })
    }

    #[test]
    fn only_the_target_and_its_own_popups_show_the_target() {
        let shows = |r| shows_target(r, TARGET, TARGET_THREAD);
        assert!(shows(root(TARGET, TARGET, 0, false)));
        // A dialog, tooltip or dropdown owned by the target.
        assert!(shows(root(0x2000, TARGET, 5, false)));
        // A popup menu opened by the target's UI thread.
        assert!(shows(root(0x2000, 0x2000, TARGET_THREAD, true)));
        // Another app's window (a Remote Desktop session, a toast).
        assert!(!shows(root(0x3000, 0x3000, 9, false)));
        // Another top-level window of the same app and thread.
        assert!(!shows(root(0x3000, 0x3000, TARGET_THREAD, false)));
        // A menu of another thread, and a window owned by someone else.
        assert!(!shows(root(0x3000, 0x3000, 9, true)));
        assert!(!shows(root(0x3000, 0x4000, TARGET_THREAD, false)));
        // No window at the point, or the target's thread is unknown.
        assert!(!shows(None));
        assert!(!shows_target(root(0x2000, 0x2000, 0, true), TARGET, 0));
    }

    /// Injected hit tests stand in for WindowFromPoint: `cover` is the rect
    /// of a window in front of a 1600x900 target at (100, 100).
    #[test]
    fn a_window_in_front_of_any_part_of_the_capture_is_found() {
        let region = Rect::new(100, 100, 1600, 900);
        let points = sample_points(region);
        let other = root(0x3000, 0x3000, 9, false);
        let hit = |cover: Rect, front: Option<RootAt>| {
            first_covered(&points, TARGET, TARGET_THREAD, |p| {
                if cover.contains(p.x, p.y) {
                    front
                } else {
                    root(TARGET, TARGET, 0, false)
                }
            })
        };
        let nothing = Rect::new(0, 0, 0, 0);
        assert_eq!(hit(nothing, other), None);
        // A full-screen remote session in front.
        assert!(hit(Rect::new(0, 0, 1920, 1080), other).is_some());
        // A 360x100 notification toast over the bottom-right corner.
        let toast = Rect::new(1350, 890, 360, 100);
        let found = hit(toast, other).unwrap();
        assert!(toast.contains(found.x, found.y));
        // A window covering only the left third.
        assert!(hit(Rect::new(0, 0, 640, 1080), other).is_some());
        // The target's own dialog and menu do not count.
        assert_eq!(
            hit(
                Rect::new(500, 300, 400, 300),
                root(0x2000, TARGET, 5, false)
            ),
            None
        );
        let menu = root(0x2000, 0x2000, TARGET_THREAD, true);
        assert_eq!(hit(Rect::new(120, 130, 300, 500), menu), None);
        // An unreadable point refuses rather than allows.
        assert!(hit(Rect::new(0, 0, 400, 400), None).is_some());
        // A one-pixel strip along the edge (auto-hide taskbar) is not sampled.
        assert_eq!(hit(Rect::new(0, 998, 1920, 2), other), None);
    }

    #[test]
    fn visible_frame_prefers_dwm_bounds_inside_the_window_rect() {
        // Maximized: GetWindowRect reaches 8 px past a 1920x1040 work area.
        let maximized = Rect::new(-8, -8, 1936, 1056);
        let frame = Rect::new(0, 0, 1920, 1040);
        assert_eq!(visible_frame(Some(frame), maximized), frame);
        // Normal window: 7 px invisible borders left, right and bottom.
        let normal = Rect::new(93, 50, 814, 607);
        assert_eq!(
            visible_frame(Some(Rect::new(100, 50, 800, 600)), normal),
            Rect::new(100, 50, 800, 600)
        );
        // No DWM bounds, empty ones, or ones outside GetWindowRect: fall back.
        for bad in [
            None,
            Some(Rect::new(100, 50, 0, 600)),
            Some(Rect::new(90, 50, 800, 600)),
            Some(Rect::new(2000, 2000, 10, 10)),
        ] {
            assert_eq!(visible_frame(bad, normal), normal, "{bad:?}");
        }
    }

    /// A window this test thread creates and destroys; it is shown only when
    /// asked, never activated, and gets no input.
    #[cfg(windows)]
    struct TestWindow(windows_sys::Win32::Foundation::HWND);

    #[cfg(windows)]
    impl TestWindow {
        fn new(ex: u32, style: u32, rect: Rect, owner: isize, cloak: bool, show: bool) -> Self {
            use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, LWA_ALPHA, SW_SHOWNOACTIVATE, SetLayeredWindowAttributes,
                ShowWindow, WS_EX_LAYERED,
            };
            /// SS_NOTIFY: a STATIC without it answers HTTRANSPARENT to hit tests.
            const SS_NOTIFY: u32 = 0x100;
            let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
            // SAFETY: `class` is a NUL-terminated UTF-16 buffer that outlives
            // the call; null title, menu, instance and param are allowed and
            // `owner` is null or a live window of this thread.
            let hwnd = unsafe {
                CreateWindowExW(
                    ex,
                    class.as_ptr(),
                    std::ptr::null(),
                    style | SS_NOTIFY,
                    rect.left,
                    rect.top,
                    rect.width,
                    rect.height,
                    owner as _,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            assert!(!hwnd.is_null());
            let window = Self(hwnd);
            // SAFETY: `hwnd` is this thread's live window; `one` is a valid
            // 4-byte BOOL for DWMWA_CLOAK and outlives the call.
            unsafe {
                if ex & WS_EX_LAYERED != 0 {
                    SetLayeredWindowAttributes(hwnd, 0, 1, LWA_ALPHA);
                }
                if cloak {
                    let one = 1i32;
                    let hr = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_CLOAK as u32,
                        (&one as *const i32).cast(),
                        4,
                    );
                    assert_eq!(hr, 0);
                }
                if show {
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
            }
            window
        }
    }

    #[cfg(windows)]
    impl Drop for TestWindow {
        fn drop(&mut self) {
            // SAFETY: created by this test thread and destroyed once, here.
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(self.0) };
        }
    }

    /// A hidden captioned window: GetWindowRect includes the invisible resize
    /// borders, the visible frame does not (live B2). Nothing is shown.
    #[cfg(windows)]
    #[test]
    fn visible_frame_of_a_captioned_window_drops_the_invisible_borders() {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowRect, WS_OVERLAPPEDWINDOW};
        // SAFETY: changes only this test thread's DPI context, like DpiGuard.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let rect = Rect::new(300, 300, 400, 300);
        let window = TestWindow::new(0, WS_OVERLAPPEDWINDOW, rect, 0, false, false);
        let mut r = RECT::default();
        // SAFETY: `r` is a live, writable RECT and the window is alive.
        assert_ne!(unsafe { GetWindowRect(window.0, &mut r) }, 0);
        let outer = Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
        assert_eq!(outer, rect);
        let Some(frame) = win::frame_bounds(window.0 as isize) else {
            return; // no DWM frame data: capture keeps GetWindowRect
        };
        let visible = visible_frame(Some(frame), outer);
        assert_eq!(visible, frame);
        assert_eq!(visible.top, outer.top, "{visible:?} in {outer:?}");
        assert!(visible.left > outer.left && visible.right() < outer.right());
        assert!(visible.bottom() < outer.bottom());
    }

    /// Real hit tests against windows this test creates; it sends no input
    /// and changes no focus (no-activate windows). Fails if another topmost
    /// window already covers (40, 400)..(280, 560) in this thread's units.
    /// cargo test -p autogui-control-core covering_windows_on_the_real_desktop -- --ignored --nocapture
    #[cfg(windows)]
    #[test]
    #[ignore = "shows small no-activate topmost windows for under a second"]
    fn covering_windows_on_the_real_desktop() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
            WS_POPUP,
        };
        let gui = autogui::AutoGui::with_fake(autogui::FakeBackend::new(1, 1));
        let find = |window: &TestWindow| {
            gui.get_all_windows()
                .unwrap()
                .into_iter()
                .find(|w| w.hwnd() == window.0 as isize)
                .unwrap()
        };
        let quiet = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let area = Rect::new(40, 400, 240, 160);
        let target = TestWindow::new(quiet, WS_POPUP, area, 0, false, true);
        let window = find(&target);
        let bounds = visible_bounds(&window).unwrap();
        assert_eq!(bounds.intersect(&window.box_rect().unwrap()), Some(bounds));
        let points = sample_points(bounds);
        assert!(require_shown(&window, &points, COVERED_CAPTURE).is_ok());
        let start = Instant::now();
        for _ in 0..20 {
            require_shown(&window, &points, COVERED_CAPTURE).unwrap();
        }
        println!(
            "require_shown over {} points: {:.3} ms per check",
            points.len(),
            start.elapsed().as_secs_f64() * 1000.0 / 20.0
        );
        // Creation uses this thread's (possibly DPI-scaled) coordinates; hit
        // tests use the physical bounds read back.
        let right = Rect::new(160, 400, 120, 160);
        {
            let front = TestWindow::new(quiet, WS_POPUP, right, 0, false, true);
            let covered = visible_bounds(&find(&front)).unwrap();
            let inside = autogui::center(covered);
            let outside = Point::new((bounds.left + covered.left) / 2, inside.y);
            println!("target {bounds:?}, front {covered:?}");
            assert!(matches!(
                require_shown(&window, &points, COVERED_CAPTURE),
                Err(Error::PermissionDenied(COVERED_CAPTURE))
            ));
            assert!(require_shown(&window, &[inside], COVERED_INPUT).is_err());
            assert!(require_shown(&window, &[outside], COVERED_INPUT).is_ok());
        }
        for (label, ex, owner, cloak) in [
            (
                "click-through layered",
                quiet | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                0,
                false,
            ),
            ("cloaked", quiet, 0, true),
            ("owned by the target", quiet, target.0 as isize, false),
        ] {
            let _front = TestWindow::new(ex, WS_POPUP, right, owner, cloak, true);
            assert!(
                require_shown(&window, &points, COVERED_CAPTURE).is_ok(),
                "{label}"
            );
        }
    }

    #[test]
    fn button_names() {
        assert_eq!(button(None).unwrap(), MouseButton::Left);
        assert_eq!(button(Some("right")).unwrap(), MouseButton::Right);
        assert_eq!(button(Some("middle")).unwrap(), MouseButton::Middle);
        assert!(matches!(
            button(Some("Left")),
            Err(Error::InvalidArgument(_))
        ));
        assert!(matches!(button(Some("x1")), Err(Error::InvalidArgument(_))));
    }

    #[test]
    fn nonempty_edge_patches_and_changed_pixels() {
        let p = proof();
        for (x, y) in [(0, 0), (99, 0), (0, 79), (99, 79), (50, 40)] {
            let point = p.point(Some("w1-0"), None, "c1", x, y).unwrap();
            let (region, mut frame) = p.patch(point).unwrap();
            assert!(region.width > 0 && region.height > 0);
            assert!(region.width <= 32 && region.height <= 32);
            assert_eq!(region.intersect(&p.region), Some(region));
            frame.set_pixel(0, 0, Rgb::new(4, 5, 6)).unwrap();
            assert_ne!(p.patch(point).unwrap().1, frame);
        }
    }

    #[test]
    fn sliced_sleep_polls_every_slice_and_stops_on_error() {
        let mut polls = 0;
        sleep_sliced(Duration::ZERO, || {
            polls += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(polls, 1);

        let mut polls = 0;
        let start = Instant::now();
        sleep_sliced(Duration::from_millis(200), || {
            polls += 1;
            Ok(())
        })
        .unwrap();
        assert!(start.elapsed() >= Duration::from_millis(200));
        // Slices are 16 ms, but a Windows sleep rounds up to the ~15.6 ms
        // timer tick and a busy CI runner adds more, so the poll count varies.
        // Four or more polls in 200 ms still rule out one long sleep.
        assert!(polls >= 4, "{polls} polls");

        let mut polls = 0;
        let start = Instant::now();
        let error = sleep_sliced(Duration::from_secs(5), || {
            polls += 1;
            if polls == 3 {
                Err(Error::FailSafe(Point::new(0, 0)))
            } else {
                Ok(())
            }
        });
        assert!(matches!(error, Err(Error::FailSafe(_))));
        assert_eq!(polls, 3);
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn unicode_batches_and_stop_on_cancel_or_focus_error() {
        for count in [0, 31, 32, 33, 1000] {
            let input: String = "中🙂\n\té".chars().cycle().take(count).collect();
            let mut chunks = Vec::new();
            type_chunks(&input, |part| {
                chunks.push(part.to_string());
                Ok(())
            })
            .unwrap();
            assert_eq!(chunks.concat(), input);
            assert_eq!(chunks.len(), count.div_ceil(32));
            assert!(chunks.iter().all(|part| part.chars().count() <= 32));
        }
        let mut calls = 0;
        let error = type_chunks(&"x".repeat(1000), |_| {
            calls += 1;
            if calls == 2 {
                Err(Error::PermissionDenied("focus lost"))
            } else {
                Ok(())
            }
        });
        assert!(matches!(error, Err(Error::PermissionDenied(_))));
        assert_eq!(calls, 2);
    }
}
