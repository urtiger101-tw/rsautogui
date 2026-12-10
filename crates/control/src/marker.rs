//! Action marker (SPEC §22): what the on-screen marker shows for one input
//! action and where its parts go. Pure geometry and labels, on every
//! platform; `overlay.rs` owns the window that draws a [`Layout`].
//!
//! A marker is a red ring at the input point with a short label pill next to
//! it, plus a polyline for drags and a frame around UI Automation elements.
//! Labels name the action only; they never contain typed or set text.
// Only the Windows overlay draws a layout; elsewhere `mark` is a no-op.
#![cfg_attr(not(windows), allow(dead_code))]
use autogui::{MouseButton, Point, Rect};
use std::time::Duration;

/// How long a marker stays after its action was committed.
pub(crate) const TTL: Duration = Duration::from_millis(1200);
/// Longest a drag marker stays (drag duration plus [`TTL`]).
pub(crate) const MAX_TTL: Duration = Duration::from_secs(12);
/// Most polyline points a marker keeps.
pub(crate) const MAX_PATH: usize = 64;
/// Largest marker window, in pixels, before the path and element frame are
/// dropped and only the ring and label remain.
const MAX_WINDOW_PIXELS: i64 = 8_000_000;

/// One action to mark, in Windows desktop physical pixels (origin at the
/// primary monitor's top-left).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Marker {
    /// The input point; the ring is centred here.
    pub at: Point,
    /// Drag polyline (at most [`MAX_PATH`] points), empty for other actions.
    pub path: Vec<Point>,
    /// UI Automation element or matched template frame.
    pub rect: Option<Rect>,
    /// Short English action label.
    pub label: String,
}

impl Marker {
    /// A ring at `at` with `label`.
    pub(crate) fn at(at: Point, label: impl Into<String>) -> Self {
        Self {
            at,
            path: Vec::new(),
            rect: None,
            label: label.into(),
        }
    }

    /// Adds a drag polyline, thinned to [`MAX_PATH`] points.
    pub(crate) fn with_path(mut self, points: &[Point]) -> Self {
        self.path = thin(points, MAX_PATH);
        self
    }

    /// Adds a frame; empty rectangles are ignored.
    pub(crate) fn with_rect(mut self, rect: Rect) -> Self {
        self.rect = (rect.width > 0 && rect.height > 0).then_some(rect);
        self
    }
}

/// How long a marker lingers: [`TTL`], or for a drag its duration plus
/// [`TTL`], capped at [`MAX_TTL`].
pub(crate) fn ttl(drag: Option<Duration>) -> Duration {
    drag.map_or(TTL, |d| d.saturating_add(TTL).min(MAX_TTL))
}

/// "click", "double-click", "right-click", "middle triple-click", ...
pub(crate) fn click_label(button: MouseButton, clicks: u32) -> String {
    let kind = match clicks {
        2 => "double-click",
        3 => "triple-click",
        _ => "click",
    };
    match (button, clicks) {
        (MouseButton::Left, _) => kind.to_owned(),
        (MouseButton::Right, 1) => "right-click".to_owned(),
        (MouseButton::Middle, 1) => "middle-click".to_owned(),
        (MouseButton::Right, _) => format!("right {kind}"),
        (MouseButton::Middle, _) => format!("middle {kind}"),
    }
}

/// "scroll up 3", "scroll left 1", ...: positive clicks scroll up, or
/// right when horizontal.
pub(crate) fn scroll_label(clicks: i32, horizontal: bool) -> String {
    let direction = match (horizontal, clicks > 0) {
        (false, true) => "up",
        (false, false) => "down",
        (true, true) => "right",
        (true, false) => "left",
    };
    format!("scroll {direction} {}", clicks.unsigned_abs())
}

pub(crate) const MOVE: &str = "move";
pub(crate) const DRAG: &str = "drag";
pub(crate) const CLICK_IMAGE: &str = "click image";
pub(crate) const SET_VALUE: &str = "set value";

/// At most `max` points (at least 2), evenly spread, always keeping the first
/// and last point.
pub(crate) fn thin(points: &[Point], max: usize) -> Vec<Point> {
    let max = max.max(2);
    if points.len() <= max {
        return points.to_vec();
    }
    let last = points.len() - 1;
    (0..max).map(|i| points[i * last / (max - 1)]).collect()
}

/// Where a marker's parts go. `window` is in desktop pixels; every other
/// field is relative to the window's top-left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    pub window: Rect,
    /// Bounding box of the ring (outer edge of the pen).
    pub ring: Rect,
    /// The label pill.
    pub label: Rect,
    pub path: Vec<(i32, i32)>,
    pub rect: Option<Rect>,
    /// Red pen width; the white outline is two pixels wider.
    pub pen: i32,
}

fn scale(value: i32, dpi: u32) -> i32 {
    let dpi = i64::from(dpi.max(96));
    i32::try_from(i64::from(value) * dpi / 96).unwrap_or(i32::MAX)
}

/// The smallest rectangle covering `a` and `b`.
fn union(a: Rect, b: Rect) -> Rect {
    let left = a.left.min(b.left);
    let top = a.top.min(b.top);
    let right = a.right().max(b.right());
    let bottom = a.bottom().max(b.bottom());
    Rect::new(
        left,
        top,
        right.saturating_sub(left),
        bottom.saturating_sub(top),
    )
}

fn inflate(r: Rect, by: i32) -> Rect {
    Rect::new(
        r.left.saturating_sub(by),
        r.top.saturating_sub(by),
        r.width.saturating_add(by.saturating_mul(2)),
        r.height.saturating_add(by.saturating_mul(2)),
    )
}

fn relative(r: Rect, origin: Rect) -> Rect {
    Rect::new(
        r.left.saturating_sub(origin.left),
        r.top.saturating_sub(origin.top),
        r.width,
        r.height,
    )
}

fn area(r: Rect) -> i64 {
    i64::from(r.width.max(0)) * i64::from(r.height.max(0))
}

/// Places `marker` for a monitor with `dpi` (96 = 100 %) whose bounds are
/// `monitor`; `text` is the measured label text size in pixels.
///
/// The ring is 44 px across at 96 DPI with a 3 px pen (at least 2). The label
/// sits right of the ring, flips left at the monitor's right edge, and goes
/// above (or below) the ring when neither side fits; it is kept inside the
/// monitor vertically. When the window covering everything would exceed
/// 8 megapixels, the path and frame are dropped.
pub(crate) fn layout(marker: &Marker, dpi: u32, text: (i32, i32), monitor: Rect) -> Layout {
    let diameter = scale(44, dpi);
    let radius = diameter / 2;
    let pen = scale(3, dpi).max(2);
    let gap = scale(6, dpi);
    let ring = Rect::new(
        marker.at.x.saturating_sub(radius),
        marker.at.y.saturating_sub(radius),
        diameter,
        diameter,
    );
    let width = text
        .0
        .max(0)
        .saturating_add(scale(8, dpi).saturating_mul(2));
    let height = text
        .1
        .max(0)
        .saturating_add(scale(3, dpi).saturating_mul(2));
    let clamp_y = |top: i32| {
        top.min(monitor.bottom().saturating_sub(height))
            .max(monitor.top)
    };
    let clamp_x = |left: i32| {
        left.min(monitor.right().saturating_sub(width))
            .max(monitor.left)
    };
    let middle = clamp_y(marker.at.y.saturating_sub(height / 2));
    let right = ring.right().saturating_add(gap);
    let left = ring.left.saturating_sub(gap).saturating_sub(width);
    let label = if right.saturating_add(width) <= monitor.right() {
        Rect::new(right, middle, width, height)
    } else if left >= monitor.left {
        Rect::new(left, middle, width, height)
    } else {
        let x = clamp_x(marker.at.x.saturating_sub(width / 2));
        let above = ring.top.saturating_sub(gap).saturating_sub(height);
        let y = if above >= monitor.top {
            above
        } else {
            clamp_y(ring.bottom().saturating_add(gap))
        };
        Rect::new(x, y, width, height)
    };
    let margin = pen.saturating_add(2);
    let core = union(ring, label);
    let mut full = core;
    for p in &marker.path {
        full = union(full, Rect::new(p.x, p.y, 1, 1));
    }
    if let Some(rect) = marker.rect {
        full = union(full, rect);
    }
    let full = inflate(full, margin);
    let (window, path, rect) = if area(full) > MAX_WINDOW_PIXELS {
        (inflate(core, margin), Vec::new(), None)
    } else {
        (full, marker.path.clone(), marker.rect)
    };
    Layout {
        window,
        ring: relative(ring, window),
        label: relative(label, window),
        path: path
            .iter()
            .map(|p| {
                (
                    p.x.saturating_sub(window.left),
                    p.y.saturating_sub(window.top),
                )
            })
            .collect(),
        rect: rect.map(|r| relative(r, window)),
        pen,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONITOR: Rect = Rect {
        left: 0,
        top: 0,
        width: 1920,
        height: 1080,
    };

    fn inside(outer: Rect, inner: Rect) -> bool {
        inner.left >= 0
            && inner.top >= 0
            && inner.right() <= outer.width
            && inner.bottom() <= outer.height
    }

    fn within_monitor(layout: &Layout, monitor: Rect) -> bool {
        let label = Rect::new(
            layout.window.left + layout.label.left,
            layout.window.top + layout.label.top,
            layout.label.width,
            layout.label.height,
        );
        label.left >= monitor.left
            && label.top >= monitor.top
            && label.right() <= monitor.right()
            && label.bottom() <= monitor.bottom()
    }

    #[test]
    fn labels_name_the_action_only() {
        assert_eq!(click_label(MouseButton::Left, 1), "click");
        assert_eq!(click_label(MouseButton::Left, 2), "double-click");
        assert_eq!(click_label(MouseButton::Left, 3), "triple-click");
        assert_eq!(click_label(MouseButton::Right, 1), "right-click");
        assert_eq!(click_label(MouseButton::Middle, 1), "middle-click");
        assert_eq!(click_label(MouseButton::Right, 2), "right double-click");
        assert_eq!(scroll_label(3, false), "scroll up 3");
        assert_eq!(scroll_label(-2, false), "scroll down 2");
        assert_eq!(scroll_label(1, true), "scroll right 1");
        assert_eq!(scroll_label(-100, true), "scroll left 100");
        assert_eq!(scroll_label(i32::MIN, false), "scroll down 2147483648");
        for label in [MOVE, DRAG, CLICK_IMAGE, SET_VALUE] {
            assert!(label.is_ascii() && label.len() <= 16, "{label}");
        }
    }

    #[test]
    fn ttl_covers_drags_and_is_capped() {
        assert_eq!(ttl(None), TTL);
        assert_eq!(
            ttl(Some(Duration::from_millis(300))),
            Duration::from_millis(1500)
        );
        assert_eq!(ttl(Some(Duration::from_secs(60))), MAX_TTL);
        assert_eq!(ttl(Some(Duration::MAX)), MAX_TTL);
    }

    #[test]
    fn thin_keeps_endpoints_and_limit() {
        let points: Vec<Point> = (0..256).map(|i| Point::new(i, -i)).collect();
        let thinned = thin(&points, MAX_PATH);
        assert_eq!(thinned.len(), MAX_PATH);
        assert_eq!(thinned.first(), points.first());
        assert_eq!(thinned.last(), points.last());
        assert!(thinned.windows(2).all(|w| w[0].x < w[1].x));
        assert_eq!(thin(&points[..10], MAX_PATH), points[..10].to_vec());
        assert_eq!(thin(&points, 0).len(), 2);
        assert!(thin(&[], MAX_PATH).is_empty());
        let marker = Marker::at(Point::new(0, 0), DRAG).with_path(&points);
        assert_eq!(marker.path.len(), MAX_PATH);
    }

    #[test]
    fn empty_frames_are_ignored() {
        let marker = Marker::at(Point::new(5, 5), "invoke").with_rect(Rect::new(0, 0, 0, 10));
        assert_eq!(marker.rect, None);
        let marker = Marker::at(Point::new(5, 5), "invoke").with_rect(Rect::new(0, 0, 10, 10));
        assert_eq!(marker.rect, Some(Rect::new(0, 0, 10, 10)));
    }

    #[test]
    fn layout_scales_with_dpi() {
        let marker = Marker::at(Point::new(500, 500), "click");
        let small = layout(&marker, 96, (40, 16), MONITOR);
        let big = layout(&marker, 192, (80, 32), MONITOR);
        assert_eq!(small.ring.width, 44);
        assert_eq!(big.ring.width, 88);
        assert_eq!(small.pen, 3);
        assert_eq!(big.pen, 6);
        assert_eq!(big.label.width, small.label.width * 2);
        assert_eq!(big.label.height, small.label.height * 2);
        // Lower-than-96 DPI reports are treated as 100 %; the pen stays visible.
        assert_eq!(layout(&marker, 0, (40, 16), MONITOR).ring.width, 44);
        assert!(layout(&marker, 96, (40, 16), MONITOR).pen >= 2);
    }

    #[test]
    fn window_contains_every_part() {
        let path: Vec<Point> = (0..10)
            .map(|i| Point::new(400 + i * 30, 300 + i * 7))
            .collect();
        let marker = Marker::at(Point::new(400, 300), DRAG)
            .with_path(&path)
            .with_rect(Rect::new(350, 250, 400, 200));
        let l = layout(&marker, 120, (50, 18), MONITOR);
        assert!(inside(l.window, l.ring));
        assert!(inside(l.window, l.label));
        let rect = l.rect.expect("frame kept");
        assert!(inside(l.window, rect));
        assert_eq!(l.path.len(), 10);
        for &(x, y) in &l.path {
            assert!(x >= 0 && y >= 0 && x < l.window.width && y < l.window.height);
        }
        // The ring is centred on the input point.
        assert_eq!(
            (
                l.window.left + l.ring.left + l.ring.width / 2,
                l.window.top + l.ring.top + l.ring.height / 2
            ),
            (400, 300)
        );
        // The label sits to the right of the ring by default.
        assert!(l.label.left >= l.ring.right());
    }

    #[test]
    fn label_flips_at_monitor_edges() {
        // Right edge: the label moves to the left of the ring.
        let l = layout(
            &Marker::at(Point::new(1910, 500), "double-click"),
            96,
            (80, 16),
            MONITOR,
        );
        assert!(l.label.right() <= l.ring.left);
        assert!(within_monitor(&l, MONITOR));
        // Bottom edge: the label stays on the monitor.
        let l = layout(
            &Marker::at(Point::new(800, 1078), "click"),
            96,
            (40, 16),
            MONITOR,
        );
        assert!(within_monitor(&l, MONITOR));
        // Too narrow for either side: above the ring, or below at the top.
        let narrow = Rect::new(0, 0, 100, 1080);
        let l = layout(
            &Marker::at(Point::new(50, 500), "click"),
            96,
            (60, 16),
            narrow,
        );
        assert!(l.label.bottom() <= l.ring.top);
        assert!(within_monitor(&l, narrow));
        let l = layout(
            &Marker::at(Point::new(50, 5), "click"),
            96,
            (60, 16),
            narrow,
        );
        assert!(l.label.top >= l.ring.bottom());
        assert!(within_monitor(&l, narrow));
    }

    #[test]
    fn negative_origin_monitor() {
        // A monitor left of and above the primary one.
        let monitor = Rect::new(-2560, -1440, 2560, 1440);
        let l = layout(
            &Marker::at(Point::new(-5, -700), "click"),
            144,
            (60, 24),
            monitor,
        );
        assert!(within_monitor(&l, monitor));
        assert!(l.label.right() <= l.ring.left);
        assert!(l.window.left < 0 && l.window.top < 0);
        assert_eq!(l.window.left + l.ring.left + l.ring.width / 2, -5);
    }

    #[test]
    fn huge_windows_fall_back_to_ring_and_label() {
        let path = [Point::new(0, 0), Point::new(7680, 4320)];
        let marker = Marker::at(Point::new(0, 0), DRAG)
            .with_path(&path)
            .with_rect(Rect::new(0, 0, 7680, 4320));
        let monitor = Rect::new(0, 0, 7680, 4320);
        let l = layout(&marker, 96, (40, 16), monitor);
        assert!(l.path.is_empty());
        assert_eq!(l.rect, None);
        assert!(area(l.window) <= MAX_WINDOW_PIXELS);
        assert!(inside(l.window, l.ring));
        assert!(inside(l.window, l.label));
        // A large but allowed span keeps its path.
        let ok = Marker::at(Point::new(0, 0), DRAG)
            .with_path(&[Point::new(0, 0), Point::new(1900, 1000)]);
        assert_eq!(layout(&ok, 96, (40, 16), MONITOR).path.len(), 2);
    }
}
