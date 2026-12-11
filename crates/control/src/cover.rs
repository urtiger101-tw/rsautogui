//! Whether a window capture or pointer input would show, or land on, another
//! window than its target (SPEC §21): the target's visible frame, a z-order
//! walk over the windows in front of it (primary), and a hit-test grid
//! (second check). Shared by MCP `capture`/`vision_ask`, the pointer proofs,
//! `click_image` and the CLI `capture`, `locate` and `click` commands.
use crate::cli::capture_region;
use autogui::{AutoGui, Display, Error, Point, Rect, Result, Screenshot, Window};

/// A window capture refused: part of the region would show another window.
pub(crate) const COVERED_CAPTURE: &str = "another window covers the target window; bring it to the front, or use display_capture deliberately";
/// An image click refused at click time.
pub(crate) const COVERED_IMAGE: &str =
    "another window covers the image's click point; bring the target to the front, then retry";

/// Sample points per axis of the hit-test grid.
const COVER_GRID: i64 = 7;
/// Distance of the outer grid rows and columns from the region's edges
/// (less on short axes): clear of a neighbour's invisible resize border
/// (7 px at 100% DPI, 11 px at 150%). The z-order walk covers the edges.
const COVER_INSET: i64 = 24;
/// A capture ignores overlaps thinner than this many pixels (an auto-hide
/// taskbar's strip along a maximized window); input points count any overlap.
pub(crate) const CAPTURE_SLIVER: i32 = 4;

/// What a coverage check protects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// The pixels of a capture: overlaps thinner than [`CAPTURE_SLIVER`] and
    /// hit-tested windows excluded from capture do not count.
    Capture,
    /// Where input lands: any overlap and any hit-tested window counts.
    Input,
}

impl Purpose {
    fn sliver(self) -> i32 {
        match self {
            Self::Capture => CAPTURE_SLIVER,
            Self::Input => 0,
        }
    }
}
/// Longest z-order walk. A longer one (or a z-order loop while windows
/// change) refuses.
const MAX_LAYERS: usize = 4096;

/// How a layered window blends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layered {
    /// Not layered.
    No,
    /// `SetLayeredWindowAttributes` with `LWA_ALPHA`: constant alpha.
    Alpha(u8),
    /// `SetLayeredWindowAttributes` without `LWA_ALPHA` (colour key only).
    Unblended,
    /// No attributes: per-pixel alpha from `UpdateLayeredWindow`, unknowable.
    PerPixel,
}

/// The window classes the rules name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// `#32768`, a popup menu.
    Menu,
    /// `ComboLBox`, a native combo box's dropdown list (owned by no one).
    ComboList,
    /// `tooltips_class32`, a common-controls tooltip.
    Tooltip,
    /// `SysShadow`, the system's menu and tooltip shadow.
    Shadow,
    Other,
}

/// A top-level window as the coverage rules see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Layer {
    pub hwnd: isize,
    /// DWM frame bounds (else GetWindowRect), desktop physical pixels.
    pub frame: Rect,
    pub visible: bool,
    pub minimized: bool,
    /// DWMWA_CLOAKED: not drawn (another virtual desktop, suspended app).
    pub cloaked: bool,
    /// WDA_EXCLUDEFROMCAPTURE: never in a capture (AutoGui's notice/marker).
    pub excluded: bool,
    /// The target is on its owner (GW_OWNER) chain.
    pub owned_by_target: bool,
    /// Its UI thread.
    pub thread: u32,
    pub kind: Kind,
    pub layered: Layered,
}

impl Layer {
    fn same_thread(&self, target_thread: u32) -> bool {
        target_thread != 0 && self.thread == target_thread
    }

    /// The target's own content: a window it owns (GW_OWNER chain), or an
    /// unowned transient window of a known class (menu, combo box list,
    /// tooltip) on the target's UI thread. Other unowned windows of that
    /// thread, frameless WS_POPUP ones included (a second window of a Qt,
    /// WPF, WinForms or Electron app), are not. A `#32768` menu opened from
    /// another window of the same thread passes too.
    fn targets_own(&self, target_thread: u32) -> bool {
        self.owned_by_target
            || (self.same_thread(target_thread)
                && matches!(self.kind, Kind::Menu | Kind::ComboList | Kind::Tooltip))
    }
}

/// Whether `layer`, in front of the target, shows in `area`. Hidden,
/// minimized, cloaked and capture-excluded windows never do; neither do the
/// target's own popups nor, for a capture, overlaps thinner than
/// [`CAPTURE_SLIVER`]. A layered window counts unless its constant alpha is
/// 0; a per-pixel-alpha one counts (fail closed) unless it is a `SysShadow`
/// or on the target's thread.
pub(crate) fn covers(layer: &Layer, target_thread: u32, area: Rect, purpose: Purpose) -> bool {
    let sliver = purpose.sliver();
    if !layer.visible || layer.minimized || layer.cloaked || layer.excluded {
        return false;
    }
    let Some(overlap) = layer.frame.intersect(&area) else {
        return false;
    };
    if overlap.width < sliver || overlap.height < sliver || layer.targets_own(target_thread) {
        return false;
    }
    match layer.layered {
        Layered::No | Layered::Unblended => true,
        Layered::Alpha(alpha) => alpha != 0,
        Layered::PerPixel => !(layer.kind == Kind::Shadow || layer.same_thread(target_thread)),
    }
}

/// The first window in front of the target (`layers`, from just above it
/// upwards) that shows in `area`.
pub(crate) fn covering_layer(
    layers: &[Layer],
    target_thread: u32,
    area: Rect,
    purpose: Purpose,
) -> Option<&Layer> {
    layers
        .iter()
        .find(|layer| covers(layer, target_thread, area, purpose))
}

/// Whether the windows in front of the target show in any of `areas`;
/// `walk` is `None` when the z-order walk did not end (more than
/// [`MAX_LAYERS`] windows, or a loop while windows change): fail closed.
pub(crate) fn walk_covers(
    walk: Option<&[Layer]>,
    target_thread: u32,
    areas: &[Rect],
    purpose: Purpose,
) -> bool {
    walk.is_none_or(|layers| {
        areas
            .iter()
            .any(|&area| covering_layer(layers, target_thread, area, purpose).is_some())
    })
}

/// Whether the window hit-tested at a point is acceptable: the target or
/// its own content ([`Layer`] rules), or, for a capture, a window excluded
/// from capture (the z-order walk judged what shows through it). No window
/// at all counts as covered. Hidden, cloaked and click-through windows are
/// skipped by the hit test itself.
pub(crate) fn shows_target(
    root: Option<&Layer>,
    target: isize,
    target_thread: u32,
    purpose: Purpose,
) -> bool {
    root.is_some_and(|r| {
        r.hwnd == target
            || r.targets_own(target_thread)
            || (purpose == Purpose::Capture && r.excluded)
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

/// The grid of desktop points hit-tested inside a capture region.
pub(crate) fn sample_points(region: Rect) -> Vec<Point> {
    let xs = sample_axis(region.left, region.width);
    sample_axis(region.top, region.height)
        .into_iter()
        .flat_map(|y| xs.iter().map(move |&x| Point::new(x, y)))
        .collect()
}

/// The first of `points` whose hit-tested window does not show the target.
pub(crate) fn first_covered(
    points: &[Point],
    target: isize,
    target_thread: u32,
    purpose: Purpose,
    mut root_at: impl FnMut(Point) -> Option<Layer>,
) -> Option<Point> {
    points
        .iter()
        .copied()
        .find(|&p| !shows_target(root_at(p).as_ref(), target, target_thread, purpose))
}

/// The visible frame: DWM's extended frame bounds when they are non-empty
/// and inside `rect` (GetWindowRect), else `rect`. GetWindowRect includes
/// the invisible resize borders (and, maximized, a strip past the monitor),
/// where the windows behind show through.
pub(crate) fn visible_frame(frame: Option<Rect>, rect: Rect) -> Rect {
    match frame {
        Some(f) if f.width > 0 && f.height > 0 && rect.intersect(&f) == Some(f) => f,
        _ => rect,
    }
}

/// What a capture or proof check needs from its target window; a trait so
/// tests can inject it.
pub(crate) trait Target {
    /// Foreground and not minimized.
    fn active(&self) -> Result<()>;
    /// The visible frame ([`visible_frame`]), desktop physical pixels.
    /// `Window::box_rect` keeps GetWindowRect for every other caller.
    fn visible_bounds(&self) -> Result<Rect>;
    /// Refuses with `PermissionDenied(message)` when a window in front of
    /// the target shows in any of `areas` (z-order walk) or is hit-tested at
    /// any of `points`, judged for `purpose`.
    fn require_shown(
        &self,
        areas: &[Rect],
        purpose: Purpose,
        points: &[Point],
        message: &'static str,
    ) -> Result<()>;
}

impl Target for Window {
    fn active(&self) -> Result<()> {
        crate::cli::active(self)
    }

    fn visible_bounds(&self) -> Result<Rect> {
        let rect = self.box_rect()?;
        Ok(visible_frame(win::frame_bounds(self.hwnd()), rect))
    }

    fn require_shown(
        &self,
        areas: &[Rect],
        purpose: Purpose,
        points: &[Point],
        message: &'static str,
    ) -> Result<()> {
        let target = self.hwnd();
        let thread = win::window_thread(target);
        let walk = win::layers_above(target);
        let in_front = walk_covers(walk.as_deref(), thread, areas, purpose);
        let hit = || first_covered(points, target, thread, purpose, |p| win::root_at(p, target));
        if in_front || hit().is_some() {
            return Err(Error::PermissionDenied(message));
        }
        Ok(())
    }
}

/// Capture rule: nothing in front shows in `region` (z-order walk) and its
/// hit-test grid reaches the target.
pub(crate) fn require_region_shown(
    target: &dyn Target,
    region: Rect,
    message: &'static str,
) -> Result<()> {
    target.require_shown(&[region], Purpose::Capture, &sample_points(region), message)
}

/// Input rule: every point shows and reaches the target.
pub(crate) fn require_points_shown(
    target: &dyn Target,
    points: &[Point],
    message: &'static str,
) -> Result<()> {
    let areas: Vec<Rect> = points.iter().map(|p| Rect::new(p.x, p.y, 1, 1)).collect();
    target.require_shown(&areas, Purpose::Input, points, message)
}

/// A window capture's geometry: the visible frame and its part on `display`
/// (default: the primary screen), which is the captured region.
pub(crate) fn visible_geometry(
    gui: &AutoGui,
    target: &dyn Target,
    display: Option<&Display>,
) -> Result<(Rect, Rect)> {
    let bounds = target.visible_bounds()?;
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

/// Reads `region` of an active target only when no other window shows in
/// it, checked before (so covered pixels are never read) and again after
/// the read (a window that appeared meanwhile discards the frame).
pub(crate) fn read_uncovered(
    gui: &mut AutoGui,
    target: &dyn Target,
    display: Option<&Display>,
    region: Rect,
) -> Result<Screenshot> {
    require_region_shown(target, region, COVERED_CAPTURE)?;
    let frame = capture_region(gui, display, region)?;
    target.active()?;
    require_region_shown(target, region, COVERED_CAPTURE)?;
    Ok(frame)
}

#[cfg(windows)]
mod win {
    use super::{Kind, Layer, Layered, MAX_LAYERS, Point, Rect};
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
    };
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        SetThreadDpiAwarenessContext,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GW_HWNDPREV, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetLayeredWindowAttributes, GetWindow,
        GetWindowDisplayAffinity, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
        IsIconic, IsWindowVisible, LWA_ALPHA, WDA_EXCLUDEFROMCAPTURE, WS_EX_LAYERED,
    };

    /// Longest owner chain followed from a window towards the target.
    const MAX_OWNERS: usize = 64;

    /// Physical-pixel window rectangles on this thread until dropped, like
    /// the library's DpiGuard.
    struct PhysicalPixels(DPI_AWARENESS_CONTEXT);

    impl PhysicalPixels {
        fn enter() -> Self {
            // SAFETY: changes only the calling thread's DPI context; the
            // previous context (or null) is kept and restored on drop.
            Self(unsafe {
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
            })
        }
    }

    impl Drop for PhysicalPixels {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: restores the context this guard replaced.
                unsafe { SetThreadDpiAwarenessContext(self.0) };
            }
        }
    }

    /// The UI thread of `hwnd`, or 0 when the handle is gone.
    pub(super) fn window_thread(hwnd: isize) -> u32 {
        // SAFETY: GetWindowThreadProcessId takes the HWND by value, accepts a
        // null process-id pointer and returns 0 for invalid handles.
        unsafe { GetWindowThreadProcessId(hwnd as HWND, std::ptr::null_mut()) }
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
        (hr == 0).then(|| to_rect(rect))
    }

    fn to_rect(r: RECT) -> Rect {
        Rect::new(
            r.left,
            r.top,
            r.right.saturating_sub(r.left),
            r.bottom.saturating_sub(r.top),
        )
    }

    /// Whether `target` is on `hwnd`'s owner chain.
    fn owned_by(hwnd: HWND, target: isize) -> bool {
        let mut owner = hwnd;
        for _ in 0..MAX_OWNERS {
            // SAFETY: GetWindow takes the HWND by value and returns null for
            // invalid handles or the end of the chain.
            owner = unsafe { GetWindow(owner, GW_OWNER) };
            if owner.is_null() {
                return false;
            }
            if owner as isize == target {
                return true;
            }
        }
        false
    }

    fn layered(hwnd: HWND) -> Layered {
        let (mut key, mut alpha, mut flags) = (0u32, 0u8, 0u32);
        // SAFETY: the three out pointers are live, writable locals of the
        // types the call writes; it fails cleanly (0) when the window has no
        // layered attributes (UpdateLayeredWindow) or is gone.
        if unsafe { GetLayeredWindowAttributes(hwnd, &mut key, &mut alpha, &mut flags) } == 0 {
            Layered::PerPixel
        } else if flags & LWA_ALPHA != 0 {
            Layered::Alpha(alpha)
        } else {
            Layered::Unblended
        }
    }

    /// Everything the rules need about `hwnd`. Call with [`PhysicalPixels`]
    /// held, for the GetWindowRect fallback.
    fn describe(hwnd: isize, target: isize) -> Layer {
        let handle = hwnd as HWND;
        let mut class = [0u16; 32];
        let mut cloaked = 0u32;
        let mut affinity = 0u32;
        let mut outer = RECT::default();
        // SAFETY: each call takes the HWND by value and fails cleanly (0,
        // null or an error HRESULT) if the window has gone; every out
        // pointer is a live, writable local of the size passed (`class`
        // holds `class.len()` u16s including the terminator, `cloaked` is the
        // 4-byte value DWMWA_CLOAKED writes).
        let (visible, minimized, ex_style, thread, class_len, cloak_hr, affinity_ok, rect_ok) = unsafe {
            (
                IsWindowVisible(handle) != 0,
                IsIconic(handle) != 0,
                GetWindowLongW(handle, GWL_EXSTYLE) as u32,
                GetWindowThreadProcessId(handle, std::ptr::null_mut()),
                GetClassNameW(handle, class.as_mut_ptr(), class.len() as i32),
                DwmGetWindowAttribute(
                    handle,
                    DWMWA_CLOAKED as u32,
                    (&mut cloaked as *mut u32).cast(),
                    std::mem::size_of::<u32>() as u32,
                ),
                GetWindowDisplayAffinity(handle, &mut affinity) != 0,
                GetWindowRect(handle, &mut outer) != 0,
            )
        };
        let name = &class[..usize::try_from(class_len).map_or(0, |n| n.min(class.len()))];
        let is = |text: &str| name.iter().copied().eq(text.encode_utf16());
        let kind = if is("#32768") {
            Kind::Menu
        } else if is("ComboLBox") {
            Kind::ComboList
        } else if is("tooltips_class32") {
            Kind::Tooltip
        } else if is("SysShadow") {
            Kind::Shadow
        } else {
            Kind::Other
        };
        let frame = frame_bounds(hwnd)
            .filter(|f| f.width > 0 && f.height > 0)
            .or(rect_ok.then(|| to_rect(outer)))
            .unwrap_or(Rect::new(0, 0, 0, 0));
        Layer {
            hwnd,
            frame,
            visible,
            minimized,
            cloaked: cloak_hr == 0 && cloaked != 0,
            excluded: affinity_ok && affinity == WDA_EXCLUDEFROMCAPTURE,
            owned_by_target: owned_by(handle, target),
            thread,
            kind,
            layered: if ex_style & WS_EX_LAYERED != 0 {
                layered(handle)
            } else {
                Layered::No
            },
        }
    }

    /// The visible top-level windows in front of `target`, nearest first
    /// (GW_HWNDPREV up to the top of the z-order). `None` when the walk
    /// exceeds [`MAX_LAYERS`].
    pub(super) fn layers_above(target: isize) -> Option<Vec<Layer>> {
        let _physical = PhysicalPixels::enter();
        let mut layers = Vec::new();
        // SAFETY: GetWindow takes the HWND by value and returns null at the
        // top of the z-order or for invalid handles.
        let mut hwnd = unsafe { GetWindow(target as HWND, GW_HWNDPREV) };
        for _ in 0..MAX_LAYERS {
            if hwnd.is_null() {
                return Some(layers);
            }
            // SAFETY: IsWindowVisible takes the HWND by value and returns 0
            // for invalid handles.
            if unsafe { IsWindowVisible(hwnd) } != 0 {
                layers.push(describe(hwnd as isize, target));
            }
            // SAFETY: as above.
            hwnd = unsafe { GetWindow(hwnd, GW_HWNDPREV) };
        }
        None
    }

    /// The top-level window hit-tested at `point`; described only when it
    /// is not `target`.
    pub(super) fn root_at(point: Point, target: isize) -> Option<Layer> {
        let hwnd = crate::commands::ui::root_window_at(point)?;
        if hwnd == target {
            // Only the handle matters for the target itself.
            return Some(Layer {
                hwnd,
                frame: Rect::new(0, 0, 0, 0),
                visible: true,
                minimized: false,
                cloaked: false,
                excluded: false,
                owned_by_target: false,
                thread: 0,
                kind: Kind::Other,
                layered: Layered::No,
            });
        }
        let _physical = PhysicalPixels::enter();
        Some(describe(hwnd, target))
    }

    /// [`describe`] for tests.
    #[cfg(test)]
    pub(super) fn describe_for_test(hwnd: isize, target: isize) -> Layer {
        let _physical = PhysicalPixels::enter();
        describe(hwnd, target)
    }
}

#[cfg(not(windows))]
mod win {
    use super::{Layer, Point, Rect};

    pub(super) fn window_thread(_: isize) -> u32 {
        0
    }
    pub(super) fn frame_bounds(_: isize) -> Option<Rect> {
        None
    }
    pub(super) fn layers_above(_: isize) -> Option<Vec<Layer>> {
        None
    }
    pub(super) fn root_at(_: Point, _: isize) -> Option<Layer> {
        None
    }
}

/// An injectable [`Target`] for tests of the capture and proof paths.
#[cfg(test)]
pub(crate) mod fake {
    use super::{Purpose, Target};
    use autogui::{Error, Point, Rect, Result};
    use std::cell::{Cell, RefCell};

    /// `(areas, purpose, points)` of one coverage check.
    pub(crate) type Check = (Vec<Rect>, Purpose, Vec<Point>);

    pub(crate) struct FakeTarget {
        pub bounds: Rect,
        /// Refuse on this coverage check (1-based); `None`: never.
        pub covered_on: Option<usize>,
        pub checks: Cell<usize>,
        /// Every coverage check.
        pub seen: RefCell<Vec<Check>>,
    }

    impl FakeTarget {
        pub(crate) fn new(bounds: Rect, covered_on: Option<usize>) -> Self {
            Self {
                bounds,
                covered_on,
                checks: Cell::new(0),
                seen: RefCell::new(Vec::new()),
            }
        }
    }

    impl Target for FakeTarget {
        fn active(&self) -> Result<()> {
            Ok(())
        }
        fn visible_bounds(&self) -> Result<Rect> {
            Ok(self.bounds)
        }
        fn require_shown(
            &self,
            areas: &[Rect],
            purpose: Purpose,
            points: &[Point],
            message: &'static str,
        ) -> Result<()> {
            self.checks.set(self.checks.get() + 1);
            self.seen
                .borrow_mut()
                .push((areas.to_vec(), purpose, points.to_vec()));
            if self.covered_on == Some(self.checks.get()) {
                return Err(Error::PermissionDenied(message));
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests;
