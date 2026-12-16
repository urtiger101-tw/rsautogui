//! Visual change wait: `wait_change`.
//!
//! Read-only: it captures frames and compares them, it never sends input.
//! A timeout is a normal result (`changed:false`), not an error.
use super::errors::invalid_arguments;
use super::input::sleep_sliced;
use super::session::Session;
use crate::cli::{active, capture_region, screen_region};
use autogui::{Display, Error, Rect, Result, Screenshot, Window};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Region {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    target: Option<String>,
    capture_id: Option<String>,
    display: Option<String>,
    region: Option<Region>,
    threshold: Option<f64>,
    tolerance: Option<u32>,
    timeout: Option<f64>,
    settle_ms: Option<u64>,
}

/// Polling parameters, separate from I/O so the loop is testable.
struct Poll {
    threshold: f64,
    tolerance: u8,
    timeout: Duration,
    settle: Duration,
    interval: Duration,
}

/// One polled frame; losing the foreground counts as a visible change.
enum Frame {
    Image(Screenshot),
    ForegroundLost,
}

#[derive(Debug, PartialEq)]
struct Outcome {
    /// Set when the change was the target losing foreground or being resized.
    reason: Option<&'static str>,
    changed: bool,
    /// Ratio that triggered the change, or the largest ratio seen.
    ratio: f64,
    bounds: Option<Rect>,
    elapsed_ms: u128,
}

/// Takes a baseline (after `settle`), then compares a new frame every
/// `interval` until the diff ratio reaches `threshold` (and is above zero) or
/// `timeout` passes. `check` runs before every slice of every wait.
fn poll_change(
    frame: &mut dyn FnMut() -> Result<Frame>,
    p: &Poll,
    check: &dyn Fn() -> Result<()>,
) -> Result<Outcome> {
    check()?;
    sleep_sliced(p.settle, check)?;
    let baseline = match frame()? {
        Frame::Image(image) => image,
        Frame::ForegroundLost => {
            return Err(Error::PermissionDenied(
                "target window lost foreground focus",
            ));
        }
    };
    let start = Instant::now();
    let mut max_ratio = 0.0f64;
    let event = |reason| Outcome {
        reason: Some(reason),
        changed: true,
        ratio: 1.0,
        bounds: None,
        elapsed_ms: start.elapsed().as_millis(),
    };
    loop {
        let remaining = p.timeout.saturating_sub(start.elapsed());
        sleep_sliced(p.interval.min(remaining), check)?;
        let image = match frame()? {
            Frame::Image(image) => image,
            Frame::ForegroundLost => return Ok(event("foreground_lost")),
        };
        if image.width != baseline.width || image.height != baseline.height {
            return Ok(event("resized"));
        }
        let diff = image.diff(&baseline, p.tolerance)?;
        max_ratio = max_ratio.max(diff.ratio);
        if diff.ratio > 0.0 && diff.ratio >= p.threshold {
            return Ok(Outcome {
                reason: None,
                changed: true,
                ratio: diff.ratio,
                bounds: diff.bounds,
                elapsed_ms: start.elapsed().as_millis(),
            });
        }
        if start.elapsed() >= p.timeout {
            return Ok(Outcome {
                reason: None,
                changed: false,
                ratio: max_ratio,
                bounds: None,
                elapsed_ms: start.elapsed().as_millis(),
            });
        }
    }
}

fn parse(args: Value) -> Result<(Args, Poll)> {
    let a: Args = serde_json::from_value(args).map_err(invalid_arguments)?;
    if a.target.is_some() == a.display.is_some() {
        return Err(Error::InvalidArgument(
            "supply exactly one of target or display",
        ));
    }
    if a.capture_id.is_some()
        && (a.display.is_none() || a.region.is_some() || a.settle_ms.unwrap_or(0) != 0)
    {
        return Err(Error::InvalidArgument(
            "capture_id requires display, no region and zero settle_ms",
        ));
    }
    let threshold = a.threshold.unwrap_or(0.01);
    if !(0.0..=1.0).contains(&threshold) {
        return Err(Error::InvalidArgument("threshold must be 0..1"));
    }
    let tolerance = u8::try_from(a.tolerance.unwrap_or(8))
        .map_err(|_| Error::InvalidArgument("tolerance must be 0..255"))?;
    let timeout = a.timeout.unwrap_or(5.0);
    if !(0.0..=30.0).contains(&timeout) {
        return Err(Error::InvalidArgument("timeout must be 0..30 seconds"));
    }
    let settle = a.settle_ms.unwrap_or(0);
    if settle > 2000 {
        return Err(Error::InvalidArgument("settle_ms must be 0..2000"));
    }
    if let Some(r) = &a.region
        && (r.width <= 0 || r.height <= 0)
    {
        return Err(Error::InvalidArgument("region must have positive size"));
    }
    let poll = Poll {
        threshold,
        tolerance,
        timeout: Duration::from_secs_f64(timeout),
        settle: Duration::from_millis(settle),
        interval: Duration::from_millis(100),
    };
    Ok((a, poll))
}

enum Source {
    Window(Window),
    Screen(Display),
}

/// Preserve Screenshot::region clipping, but read only the requested pixels.
fn cropped(bounds: Rect, crop: Option<Rect>) -> Result<Rect> {
    let Some(crop) = crop else { return Ok(bounds) };
    let r = crop
        .intersect(&Rect::new(0, 0, bounds.width, bounds.height))
        .ok_or(Error::InvalidArgument("region does not intersect image"))?;
    let overflow = Error::InvalidArgument("desktop coordinate overflow");
    let left = bounds.left.checked_add(r.left).ok_or(overflow)?;
    let top = bounds
        .top
        .checked_add(r.top)
        .ok_or(Error::InvalidArgument("desktop coordinate overflow"))?;
    Ok(Rect::new(left, top, r.width, r.height))
}

fn take_baseline(session: &mut Session, id: &str, display: &str) -> Result<(Rect, Screenshot)> {
    let proof = session
        .capture
        .take()
        .ok_or(Error::InvalidArgument("missing capture; capture again"))?;
    if proof.id != id || proof.target.is_some() || proof.display.as_deref() != Some(display) {
        return Err(Error::InvalidArgument(
            "capture does not match display; capture again",
        ));
    }
    proof.fresh()?;
    Ok((proof.region, proof.frame))
}

/// Runs the MCP tool `name` (wait_change).
pub(super) fn call(
    session: &mut Session,
    _name: &str,
    args: Value,
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    let (a, poll) = parse(args)?;
    let source = match (&a.target, &a.display) {
        (Some(key), _) => Source::Window(session.target(key)?),
        (None, Some(key)) => Source::Screen(session.display(key)?),
        (None, None) => return Err(Error::InvalidArgument("supply target or display")),
    };
    let crop = a
        .region
        .as_ref()
        .map(|r| Rect::new(r.x, r.y, r.width, r.height));
    // Explicit reuse is restricted to a display proof. Move out its full
    // pixels once; never refresh its lifetime or reuse it to authorize input.
    let mut baseline = None;
    let mut captured_region = None;
    if let (Some(id), Some(display)) = (&a.capture_id, &a.display) {
        check()?;
        let (region, frame) = take_baseline(session, id, display)?;
        captured_region = Some(region);
        baseline = Some(frame);
    }
    let mut frame = || -> Result<Frame> {
        if let Some(image) = baseline.take() {
            return Ok(Frame::Image(image));
        }
        let gui = session.gui()?;
        let frame = match &source {
            Source::Window(window) => {
                match active(window) {
                    Ok(()) => {}
                    Err(Error::PermissionDenied(_)) => return Ok(Frame::ForegroundLost),
                    Err(e) => return Err(e),
                }
                let region = cropped(screen_region(gui, window, None)?, crop)?;
                capture_region(gui, None, region)?
            }
            Source::Screen(display) => {
                display.validate()?;
                let region = match captured_region {
                    Some(r) => r,
                    None => cropped(display.bounds(), crop)?,
                };
                capture_region(gui, Some(display), region)?
            }
        };
        Ok(Frame::Image(frame))
    };
    let outcome = poll_change(&mut frame, &poll, check)?;
    let bounds = outcome
        .bounds
        .map(|b| json!({"left":b.left,"top":b.top,"width":b.width,"height":b.height}));
    let result = json!({
        "changed": outcome.changed,
        "ratio": outcome.ratio,
        "bounds": bounds,
        "elapsed_ms": outcome.elapsed_ms as u64,
    });
    let mut result = result;
    if let Some(reason) = outcome.reason {
        result["reason"] = json!(reason);
    }
    Ok(
        json!({"content":[{"type":"text","text":result.to_string()}],"structuredContent":result,"isError":false}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use autogui::Rgb;
    use std::cell::Cell;

    fn quick(timeout_ms: u64, threshold: f64) -> Poll {
        Poll {
            threshold,
            tolerance: 0,
            timeout: Duration::from_millis(timeout_ms),
            settle: Duration::ZERO,
            interval: Duration::from_millis(5),
        }
    }

    fn grey(v: u8) -> Screenshot {
        Screenshot::solid(10, 10, Rgb::new(v, v, v))
    }

    #[test]
    fn crop_matches_the_previous_post_capture_clipping() {
        let bounds = Rect::new(-100, 80, 20, 12);
        assert_eq!(cropped(bounds, None).unwrap(), bounds);
        let mut frame = Screenshot::solid(20, 12, Rgb::new(0, 0, 0));
        for (i, b) in frame.pixels.iter_mut().enumerate() {
            *b = i as u8;
        }
        for x in [-20, -5, 0, 3, 18, 25, i32::MAX] {
            for y in [-7, 0, 2, 10, 12] {
                let r = Rect::new(x, y, 10, 6);
                let actual = cropped(bounds, Some(r)).ok().map(|v| {
                    let relative =
                        Rect::new(v.left - bounds.left, v.top - bounds.top, v.width, v.height);
                    assert!(relative.left >= 0 && relative.left + relative.width <= 20);
                    assert!(relative.top >= 0 && relative.top + relative.height <= 12);
                    frame.region(relative).unwrap()
                });
                assert_eq!(actual, frame.region(r).ok());
            }
        }
    }

    #[test]
    fn saved_baseline_is_bound_fresh_and_consumed() {
        let mut session = Session::default();
        for (id, display, age, window, ok) in [
            ("c1", "d1", 0, false, true),
            ("c2", "d1", 0, false, false),
            ("c1", "d2", 0, false, false),
            ("c1", "d1", 61, false, false),
            ("c1", "d1", 0, true, false),
        ] {
            let region = Rect::new(-10, 40, 10, 10);
            session.capture = Some(crate::mcp::input::CaptureProof {
                id: "c1".into(),
                display: Some("d1".into()),
                target: window.then(|| "w1".into()),
                bounds: region,
                region,
                frame: grey(5),
                image: (5, 5),
                taken: Instant::now() - Duration::from_secs(age),
            });
            let r = take_baseline(&mut session, id, display);
            assert_eq!(r.is_ok(), ok);
            if ok {
                assert_eq!(r.unwrap(), (region, grey(5)));
            }
            assert!(take_baseline(&mut session, "c1", "d1").is_err());
        }
        for args in [
            json!({"capture_id":"c","target":"w"}),
            json!({"capture_id":"c","display":"d","settle_ms":5}),
            json!({"capture_id":"c","display":"d","region":{"x":0,"y":0,"width":1,"height":1}}),
        ] {
            assert!(parse(args).is_err());
        }
    }

    #[test]
    fn zero_timeout_compares_exactly_one_fresh_frame() {
        for (value, expected) in [(0, false), (255, true)] {
            let mut frames = [grey(0), grey(value)].into_iter();
            let out = poll_change(
                &mut || Ok(Frame::Image(frames.next().expect("unexpected extra read"))),
                &quick(0, 0.01),
                &|| Ok(()),
            )
            .unwrap();
            assert_eq!(frames.len(), 0);
            assert_eq!(out.changed, expected);
            assert_eq!(out.ratio, if expected { 1.0 } else { 0.0 });
        }
    }

    #[test]
    fn reports_change_with_ratio_and_bounds() {
        let n = Cell::new(0);
        let mut frame = || {
            n.set(n.get() + 1);
            if n.get() < 3 {
                return Ok(Frame::Image(grey(0)));
            }
            let mut f = grey(0);
            f.pixels[0..3].copy_from_slice(&[255, 255, 255]);
            Ok(Frame::Image(f))
        };
        let out = poll_change(&mut frame, &quick(1000, 0.01), &|| Ok(())).unwrap();
        assert!(out.changed);
        assert!((out.ratio - 0.01).abs() < 1e-12);
        assert_eq!(out.bounds, Some(Rect::new(0, 0, 1, 1)));
    }

    #[test]
    fn timeout_is_not_an_error_and_keeps_max_ratio() {
        let mut frame = || Ok(Frame::Image(grey(0)));
        let out = poll_change(&mut frame, &quick(30, 0.5), &|| Ok(())).unwrap();
        assert!(!out.changed);
        assert_eq!(out.ratio, 0.0);
        assert_eq!(out.bounds, None);
    }

    #[test]
    fn below_threshold_change_keeps_waiting() {
        let n = Cell::new(0);
        let mut frame = || {
            n.set(n.get() + 1);
            let mut f = grey(0);
            if n.get() > 1 {
                f.pixels[0..3].copy_from_slice(&[255, 255, 255]);
            }
            Ok(Frame::Image(f))
        };
        let out = poll_change(&mut frame, &quick(30, 0.5), &|| Ok(())).unwrap();
        assert!(!out.changed);
        assert!((out.ratio - 0.01).abs() < 1e-12);
    }

    #[test]
    fn check_error_cancels_the_wait() {
        let mut frame = || Ok(Frame::Image(grey(0)));
        let calls = Cell::new(0);
        let check = || {
            calls.set(calls.get() + 1);
            if calls.get() > 3 {
                Err(Error::Stopped)
            } else {
                Ok(())
            }
        };
        let out = poll_change(&mut frame, &quick(5000, 0.5), &check);
        assert!(matches!(out, Err(Error::Stopped)));
    }

    #[test]
    fn foreground_loss_after_baseline_is_a_change() {
        let n = Cell::new(0);
        let mut frame = || {
            n.set(n.get() + 1);
            Ok(if n.get() < 3 {
                Frame::Image(grey(0))
            } else {
                Frame::ForegroundLost
            })
        };
        let out = poll_change(&mut frame, &quick(1000, 0.5), &|| Ok(())).unwrap();
        assert!(out.changed);
        assert_eq!(out.ratio, 1.0);
        assert_eq!(out.reason, Some("foreground_lost"));
    }

    #[test]
    fn foreground_loss_at_baseline_is_an_error() {
        let mut frame = || Ok(Frame::ForegroundLost);
        let out = poll_change(&mut frame, &quick(100, 0.5), &|| Ok(()));
        assert!(matches!(out, Err(Error::PermissionDenied(_))));
    }

    #[test]
    fn size_change_is_a_change() {
        let n = Cell::new(0);
        let mut frame = || {
            n.set(n.get() + 1);
            Ok(Frame::Image(if n.get() < 2 {
                grey(0)
            } else {
                Screenshot::solid(12, 10, Rgb::new(0, 0, 0))
            }))
        };
        let out = poll_change(&mut frame, &quick(1000, 0.5), &|| Ok(())).unwrap();
        assert!(out.changed);
        assert_eq!(out.reason, Some("resized"));
        assert_eq!(out.bounds, None);
    }

    #[test]
    fn argument_validation() {
        assert!(parse(json!({})).is_err());
        assert!(parse(json!({"target":"w1-0","display":"d1-0"})).is_err());
        assert!(parse(json!({"target":"w1-0","threshold":2})).is_err());
        assert!(parse(json!({"target":"w1-0","tolerance":300})).is_err());
        assert!(parse(json!({"target":"w1-0","timeout":31})).is_err());
        assert!(parse(json!({"target":"w1-0","settle_ms":2001})).is_err());
        assert!(
            parse(json!({"target":"w1-0","region":{"x":0,"y":0,"width":0,"height":1}})).is_err()
        );
        assert!(parse(json!({"target":"w1-0","bogus":1})).is_err());
        assert!(parse(json!({"display":"d1-0","timeout":0})).is_ok());
    }
}
