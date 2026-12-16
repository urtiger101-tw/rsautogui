//! Capture-bound pointer input and bounded Unicode text batches.
use crate::cli::capture_region;
use crate::cover::{Target, require_points_shown, visible_geometry};
use autogui::{AutoGui, Display, Error, MouseButton, Point, Rect, Result, Screenshot, Window};
use std::time::{Duration, Instant};

/// Single-use proof of what the agent observed. A window capture binds a
/// target (and optional display); a display capture has no target and binds
/// only its display, with bounds equal to the captured region.
pub(super) struct CaptureProof {
    pub id: String,
    pub target: Option<String>,
    pub display: Option<String>,
    /// Window proofs: the target's visible frame (`cover::Target::visible_bounds`).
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
    pub(super) fn fresh(&self) -> Result<()> {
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
        let target = window.map(|w| w as &dyn Target);
        self.verify_on(gui, target, display, point, check)
    }

    /// [`verify`](Self::verify) against any [`Target`] (tests inject one).
    fn verify_on(
        &self,
        gui: &mut AutoGui,
        window: Option<&dyn Target>,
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
            window.active()?;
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
        self.verify_destination(window, display, point, check)
    }

    // Repeat after the marker and between clicks. The first click can
    // legitimately change pixels (selection, focus or pressed state).
    pub(super) fn verify_destination(
        &self,
        window: Option<&dyn Target>,
        display: Option<&Display>,
        point: Point,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        check()?;
        self.fresh()?;
        if let Some(display) = display {
            display.validate()?;
        }
        if let Some(window) = window {
            window.active()?;
            if window.visible_bounds()? != self.bounds {
                return Err(Error::InvalidArgument(
                    "window moved before input; capture again",
                ));
            }
            // Nothing in front may show at or receive `point` (z-order walk
            // and the hit test ui_click uses).
            require_points_shown(window, &[point], COVERED_INPUT)?;
        }
        check()
    }
}

/// Pointer input refused: the point shows or belongs to another window.
pub(crate) const COVERED_INPUT: &str =
    "another window covers the input point; bring the target to the front, then capture again";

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

    /// Review finding 4: the commit-time coverage check of a window proof
    /// (injected target; fake screen of the same pixels as the proof).
    #[test]
    fn verify_refuses_a_covered_input_point_and_checks_it_last() {
        use crate::cover::fake::FakeTarget;
        let p = CaptureProof {
            id: "c1".into(),
            target: Some("w1-0".into()),
            display: None,
            bounds: Rect::new(10, 10, 100, 80),
            region: Rect::new(10, 10, 100, 80),
            frame: Screenshot::solid(100, 80, Rgb::new(0, 0, 0)),
            image: (100, 80),
            taken: Instant::now(),
        };
        let point = p.point(Some("w1-0"), None, "c1", 50, 40).unwrap();
        let mut gui = AutoGui::with_fake(autogui::FakeBackend::new(200, 150));
        let clear = FakeTarget::new(p.bounds, None);
        p.verify_on(&mut gui, Some(&clear), None, point, &|| Ok(()))
            .unwrap();
        assert_eq!(clear.checks.get(), 1);
        let (areas, sliver, points) = clear.seen.borrow()[0].clone();
        assert_eq!(
            (areas, sliver, points),
            (
                vec![Rect::new(60, 50, 1, 1)],
                crate::cover::Purpose::Input,
                vec![point]
            )
        );
        let covered = FakeTarget::new(p.bounds, Some(1));
        assert!(matches!(
            p.verify_on(&mut gui, Some(&covered), None, point, &|| Ok(())),
            Err(Error::PermissionDenied(COVERED_INPUT))
        ));
        // A moved window fails before the coverage check.
        let moved = FakeTarget::new(Rect::new(11, 10, 100, 80), None);
        assert!(
            p.verify_on(&mut gui, Some(&moved), None, point, &|| Ok(()))
                .is_err()
        );
        assert_eq!(moved.checks.get(), 0);

        let occluded = FakeTarget::new(p.bounds, Some(2));
        let backend = autogui::FakeBackend::new(120, 100);
        let events = backend.shared_events();
        let mut gui = AutoGui::with_fake(backend);
        let result = gui.click_checked(point, 2, Duration::ZERO, MouseButton::Left, |_| {
            p.verify_destination(Some(&occluded), None, point, &|| Ok(()))
        });
        assert!(matches!(
            result,
            Err(Error::PermissionDenied(COVERED_INPUT))
        ));
        assert_eq!(
            *events.lock().unwrap(),
            ["button Left down", "button Left up"]
        );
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
