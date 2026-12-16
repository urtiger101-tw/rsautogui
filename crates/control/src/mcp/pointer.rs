//! Capture-bound pointer tools: `click_at`, `scroll`, `pointer_move`, `drag`
//! and `drag_path`. Each consumes the session's single-use capture proof.
use super::input::{drag_path, path_durations, sleep_sliced};
use super::session::{Session, decode, text};
use crate::cli::active;
use crate::marker::{self, Marker};
use autogui::{AutoGui, Display, Error, MouseButton, Point, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CapturedPoint {
    target: Option<String>,
    display: Option<String>,
    capture_id: String,
    x: i32,
    y: i32,
    button: Option<String>,
    clicks: Option<u32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PointerMove {
    target: Option<String>,
    display: Option<String>,
    capture_id: String,
    x: i32,
    y: i32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Drag {
    target: Option<String>,
    display: Option<String>,
    capture_id: String,
    x: i32,
    y: i32,
    to_x: i32,
    to_y: i32,
    button: Option<String>,
    duration_ms: Option<u64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PathPoint {
    x: i32,
    y: i32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DragPath {
    target: Option<String>,
    display: Option<String>,
    capture_id: String,
    points: Vec<PathPoint>,
    button: Option<String>,
    duration_ms: Option<u64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scroll {
    target: Option<String>,
    display: Option<String>,
    capture_id: String,
    x: i32,
    y: i32,
    clicks: i32,
    horizontal: Option<bool>,
}

/// What a capture-bound pointer call will do once its proof is verified.
enum PointerAction {
    Click(MouseButton, u32),
    Scroll(i32, bool),
    Move,
    Drag(Point, MouseButton, Duration),
    /// Image-relative points until the proof maps each one to desktop pixels.
    Path(Vec<Point>, MouseButton, Duration),
}
struct PointerCall {
    target: Option<String>,
    display: Option<String>,
    capture_id: String,
    x: i32,
    y: i32,
    action: PointerAction,
    /// Drag destination in image-relative pixels.
    to: Option<(i32, i32)>,
}

fn pointer_call(name: &str, args: Value) -> Result<PointerCall> {
    Ok(match name {
        "scroll" => {
            let a: Scroll = decode(args)?;
            if a.clicks == 0 || !(-100..=100).contains(&a.clicks) {
                return Err(Error::InvalidArgument(
                    "scroll clicks must be -100..100 and nonzero",
                ));
            }
            PointerCall {
                target: a.target,
                display: a.display,
                capture_id: a.capture_id,
                x: a.x,
                y: a.y,
                action: PointerAction::Scroll(a.clicks, a.horizontal.unwrap_or(false)),
                to: None,
            }
        }
        "pointer_move" => {
            let a: PointerMove = decode(args)?;
            PointerCall {
                target: a.target,
                display: a.display,
                capture_id: a.capture_id,
                x: a.x,
                y: a.y,
                action: PointerAction::Move,
                to: None,
            }
        }
        "drag" => {
            let a: Drag = decode(args)?;
            let duration = a.duration_ms.unwrap_or(300);
            if duration > 5000 {
                return Err(Error::InvalidArgument("duration_ms must be 0..5000"));
            }
            PointerCall {
                target: a.target,
                display: a.display,
                capture_id: a.capture_id,
                x: a.x,
                y: a.y,
                action: PointerAction::Drag(
                    Point::new(0, 0), // replaced by the mapped destination
                    super::input::button(a.button.as_deref())?,
                    Duration::from_millis(duration),
                ),
                to: Some((a.to_x, a.to_y)),
            }
        }
        "drag_path" => {
            let a: DragPath = decode(args)?;
            if !(2..=256).contains(&a.points.len()) {
                return Err(Error::InvalidArgument("points must contain 2..256 entries"));
            }
            let duration = a.duration_ms.unwrap_or(600);
            if duration > 10000 {
                return Err(Error::InvalidArgument("duration_ms must be 0..10000"));
            }
            let points: Vec<Point> = a.points.iter().map(|p| Point::new(p.x, p.y)).collect();
            let start = points[0];
            PointerCall {
                target: a.target,
                display: a.display,
                capture_id: a.capture_id,
                x: start.x,
                y: start.y,
                action: PointerAction::Path(
                    points,
                    super::input::button(a.button.as_deref())?,
                    Duration::from_millis(duration),
                ),
                to: None,
            }
        }
        _ => {
            let a: CapturedPoint = decode(args)?;
            let clicks = a.clicks.unwrap_or(1);
            if !(1..=3).contains(&clicks) {
                return Err(Error::InvalidArgument("clicks must be 1..3"));
            }
            PointerCall {
                target: a.target,
                display: a.display,
                capture_id: a.capture_id,
                x: a.x,
                y: a.y,
                action: PointerAction::Click(super::input::button(a.button.as_deref())?, clicks),
                to: None,
            }
        }
    })
}

/// Moves a held button from `from` to `to`. The primary display uses one
/// linear tween; an explicit display moves in three validated steps.
fn drag_move(
    gui: &mut AutoGui,
    display: Option<&Display>,
    from: Point,
    to: Point,
    duration: Duration,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    check()?;
    match display {
        None => gui.move_to(to.x, to.y, duration, autogui::tweens::linear)?,
        Some(display) => {
            for point in drag_path(from, to, 3) {
                // The button is held: keep cancellation and the fail-safe live.
                sleep_sliced(duration / 3, || {
                    check()?;
                    failsafe(gui)
                })?;
                gui.move_to_display(display, point)?;
            }
        }
    }
    check()
}

/// Moves a held button through `points[1..]` on an explicit display, one
/// validated display point per segment. The duration is split by segment
/// length, as in `AutoGui::drag_path`.
fn drag_path_display(
    gui: &mut AutoGui,
    display: &Display,
    points: &[Point],
    duration: Duration,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    check()?;
    let durations = path_durations(points, duration);
    // Per-move pauses would stretch a 256-point path by seconds; the segment
    // durations already pace the stroke. The pause is restored on every path.
    let pause = std::mem::take(&mut gui.settings_mut().pause);
    let mut moved = Ok(());
    for (dest, segment) in points[1..].iter().zip(durations) {
        // The button is held: keep cancellation and the fail-safe live.
        moved = sleep_sliced(segment, || {
            check()?;
            failsafe(gui)
        })
        .and_then(|()| gui.move_to_display(display, *dest));
        if moved.is_err() {
            break;
        }
    }
    gui.settings_mut().pause = pause;
    moved?;
    check()
}

/// The corner fail-safe on the current cursor position, for waits the
/// library does not perform itself.
fn failsafe(gui: &AutoGui) -> Result<()> {
    let settings = gui.settings();
    if !settings.failsafe {
        return Ok(());
    }
    let position = gui.position()?;
    if settings.failsafe_points.contains(&position) {
        Err(Error::FailSafe(position))
    } else {
        Ok(())
    }
}

/// The action marker for `action` at the verified input `point`, and how
/// long it stays. Drags show their mapped path for their duration.
fn marker_for(action: &PointerAction, point: Point) -> (Marker, Duration) {
    match action {
        PointerAction::Click(button, clicks) => (
            Marker::at(point, marker::click_label(*button, *clicks)),
            marker::TTL,
        ),
        PointerAction::Scroll(clicks, horizontal) => (
            Marker::at(point, marker::scroll_label(*clicks, *horizontal)),
            marker::TTL,
        ),
        PointerAction::Move => (Marker::at(point, marker::MOVE), marker::TTL),
        PointerAction::Drag(to, _, duration) => (
            Marker::at(point, marker::DRAG).with_path(&[point, *to]),
            marker::ttl(Some(*duration)),
        ),
        PointerAction::Path(points, _, duration) => (
            Marker::at(point, marker::DRAG).with_path(points),
            marker::ttl(Some(*duration)),
        ),
    }
}

/// Runs one capture-bound pointer tool.
pub(super) fn call(
    session: &mut Session,
    name: &str,
    args: Value,
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    let proof = session.capture.take().ok_or(Error::InvalidArgument(
        "no unused capture; call capture or display_capture first",
    ))?;
    let mut a = pointer_call(name, args)?;
    let (target, display_key) = (a.target.as_deref(), a.display.as_deref());
    let point = proof.point(target, display_key, &a.capture_id, a.x, a.y)?;
    if let (PointerAction::Drag(to, _, _), Some((x, y))) = (&mut a.action, a.to) {
        *to = proof.point(target, display_key, &a.capture_id, x, y)?;
    }
    if let PointerAction::Path(points, _, _) = &mut a.action {
        for p in points.iter_mut() {
            *p = proof.point(target, display_key, &a.capture_id, p.x, p.y)?;
        }
    }
    let window = proof
        .target
        .as_deref()
        .map(|key| session.target(key))
        .transpose()?;
    let display = proof
        .display
        .as_deref()
        .map(|key| session.display(key))
        .transpose()?;
    let show = session.marker_on();
    let gui = session.gui()?;
    proof.verify(gui, window.as_ref(), display.as_ref(), point, check)?;
    if let PointerAction::Drag(to, _, _) = a.action {
        proof.verify(gui, window.as_ref(), display.as_ref(), to, check)?;
    }
    let path_end = match &a.action {
        PointerAction::Path(points, _, _) => points.last().copied(),
        _ => None,
    };
    if let Some(last) = path_end {
        proof.verify(gui, window.as_ref(), display.as_ref(), last, check)?;
    }
    if let Some(display) = &display {
        gui.move_to_display(display, point)?;
    } else {
        gui.move_to_xy(point.x, point.y)?;
    }
    proof.verify(gui, window.as_ref(), display.as_ref(), point, check)?;
    if gui.position()? != point {
        return Err(Error::InvalidArgument(
            "cursor moved before input; capture again",
        ));
    }
    // drag_path: every waypoint, not only the ends, must show the target.
    if let (Some(window), PointerAction::Path(points, _, _)) = (window.as_ref(), &a.action) {
        crate::cover::require_points_shown(window, points, super::input::COVERED_INPUT)?;
    }
    // Markers are click-through. A click still checks its destination
    // again after this work and after each inter-click delay.
    if show {
        let (mark, ttl) = marker_for(&a.action, point);
        crate::overlay::mark(mark, ttl);
    }
    let mut detail = json!({"target":a.target,"display":a.display,"capture_id":a.capture_id,"x":point.x,"y":point.y,"note":"input sent; capture again to verify and obtain a new single-use proof"});
    match a.action {
        PointerAction::Scroll(clicks, horizontal) => {
            if horizontal {
                gui.hscroll(clicks)?;
            } else {
                gui.scroll(clicks)?;
            }
            detail["scroll_clicks"] = json!(clicks);
            detail["horizontal"] = json!(horizontal);
        }
        PointerAction::Click(button, clicks) => {
            let target = window.as_ref().map(|w| w as &dyn crate::cover::Target);
            let mut completed = 0;
            gui.click_checked(point, clicks, Duration::from_millis(50), button, |sent| {
                completed = sent;
                proof.verify_destination(target, display.as_ref(), point, check)
            })
            .map_err(|error| super::errors::partial_click(error, completed, clicks))?;
            detail["clicked"] = json!(true);
            detail["button"] = json!(format!("{button:?}").to_lowercase());
            detail["clicks"] = json!(clicks);
        }
        PointerAction::Move => {
            detail["moved"] = json!(true);
            detail["note"] = json!("cursor moved; no button or wheel input sent");
        }
        PointerAction::Drag(to, button, duration) => {
            check()?;
            if let Some(window) = &window {
                active(window)?;
            }
            gui.mouse_down(button)?;
            // The button is released on every path, including errors.
            let moved = drag_move(gui, display.as_ref(), point, to, duration, check);
            let released = gui.mouse_up(button);
            moved?;
            released?;
            detail["dragged"] = json!(true);
            detail["to"] = json!({"x":to.x,"y":to.y});
            detail["button"] = json!(format!("{button:?}").to_lowercase());
        }
        PointerAction::Path(points, button, duration) => {
            check()?;
            if let Some(window) = &window {
                active(window)?;
            }
            match &display {
                // The library holds the button, releases it on every
                // path and keeps the fail-safe on each segment.
                None => gui.drag_path(&points, duration, button)?,
                Some(display) => {
                    gui.mouse_down(button)?;
                    // The button is released on every path, including errors.
                    let moved = drag_path_display(gui, display, &points, duration, check);
                    let released = gui.mouse_up(button);
                    moved?;
                    released?;
                }
            }
            let to = points.last().copied().unwrap_or(point);
            detail["dragged"] = json!(true);
            detail["points_sent"] = json!(points.len());
            detail["to"] = json!({"x":to.x,"y":to.y});
            detail["button"] = json!(format!("{button:?}").to_lowercase());
        }
    }
    Ok(text(detail))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_name_the_action_and_follow_drags() {
        let at = Point::new(100, 200);
        let (mark, ttl) = marker_for(&PointerAction::Click(MouseButton::Right, 1), at);
        assert_eq!(
            (mark.at, mark.label.as_str(), ttl),
            (at, "right-click", marker::TTL)
        );
        assert!(mark.path.is_empty() && mark.rect.is_none());
        let (mark, _) = marker_for(&PointerAction::Scroll(-3, false), at);
        assert_eq!(mark.label, "scroll down 3");
        let (mark, _) = marker_for(&PointerAction::Move, at);
        assert_eq!(mark.label, "move");
        let to = Point::new(300, 400);
        let duration = Duration::from_millis(300);
        let (mark, ttl) = marker_for(&PointerAction::Drag(to, MouseButton::Left, duration), at);
        assert_eq!(mark.path, vec![at, to]);
        assert_eq!(ttl, marker::ttl(Some(duration)));
        let points: Vec<Point> = (0..200).map(|i| Point::new(i, i)).collect();
        let (mark, ttl) = marker_for(
            &PointerAction::Path(points.clone(), MouseButton::Left, Duration::from_secs(10)),
            points[0],
        );
        assert_eq!(mark.path.len(), marker::MAX_PATH);
        assert_eq!(mark.path.last(), points.last());
        assert_eq!(ttl, Duration::from_millis(11_200));
    }
}
