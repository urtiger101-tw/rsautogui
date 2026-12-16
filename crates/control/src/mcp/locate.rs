//! Template recognition tools: `locate` and `click_image`.
use super::session::{Session, decode, rect, text};
use crate::cli::{active, capture_region, locate_target, scaled_template};
use crate::cover::{COVERED_IMAGE, Target, require_points_shown};
use autogui::{Error, LocateOptions, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    target: String,
    display: Option<String>,
    template: String,
    region: Option<super::capture::CaptureRect>,
    confidence: Option<f64>,
    exact: Option<bool>,
    timeout: Option<f64>,
    scale: Option<f64>,
}

/// Runs `locate`, or `click_image` when `name` says so.
pub(super) fn call(
    session: &mut Session,
    name: &str,
    args: Value,
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    let a: Search = decode(args)?;
    let region = a.region.map(autogui::Rect::from);
    if let Some(r) = region
        && (r.width <= 0
            || r.height <= 0
            || r.left.checked_add(r.width).is_none()
            || r.top.checked_add(r.height).is_none())
    {
        return Err(Error::InvalidArgument(
            "search region must have positive size and valid desktop coordinates",
        ));
    }
    let display = a
        .display
        .as_deref()
        .map(|key| session.display(key))
        .transpose()?;
    let timeout = a.timeout.unwrap_or(5.0);
    if !(0.0..=30.0).contains(&timeout) {
        return Err(Error::InvalidArgument("timeout must be 0..30 seconds"));
    }
    let confidence = if a.exact.unwrap_or(false) {
        if a.confidence.is_some() {
            return Err(Error::InvalidArgument(
                "exact and confidence cannot be combined",
            ));
        }
        None
    } else {
        let value = a.confidence.unwrap_or(0.95);
        if !(0.0..=1.0).contains(&value) {
            return Err(Error::InvalidArgument("confidence must be 0..1"));
        }
        if !cfg!(feature = "opencv") {
            return Err(Error::FeatureDisabled("opencv"));
        }
        Some(value as f32)
    };
    // Checked before any file access: a UNC or device path would make
    // Windows contact another host (sending the user's credentials).
    if !std::path::Path::new(&a.template).is_absolute()
        || (cfg!(windows) && !crate::desktop::local_drive_path(&a.template))
    {
        return Err(Error::InvalidArgument(
            "template must be an absolute local image path",
        ));
    }
    if std::fs::metadata(&a.template)?.len() > 32 * 1024 * 1024 {
        return Err(Error::InvalidArgument("template file exceeds 32 MiB"));
    }
    let needle = scaled_template(&a.template, a.scale.unwrap_or(1.0))?;
    if u64::from(needle.width) * u64::from(needle.height) > 4_194_304 {
        return Err(Error::InvalidArgument("template exceeds 4 megapixels"));
    }
    if let Some(r) = region
        && (needle.width > r.width as u32 || needle.height > r.height as u32)
    {
        return Err(Error::InvalidArgument(
            "search region is smaller than the scaled template",
        ));
    }
    let window = session.target(&a.target)?;
    check()?;
    window.activate()?;
    let show = session.marker_on();
    let gui = session.gui()?;
    let (found, bounds) = locate_target(
        gui,
        &window,
        &needle,
        crate::cli::SearchOptions {
            confidence,
            timeout: Duration::from_secs_f64(timeout),
            region,
        },
        display.as_ref(),
        check,
    )?;
    let point = autogui::center(found);
    let mark = || {
        if show {
            crate::overlay::mark(
                crate::marker::Marker::at(point, crate::marker::CLICK_IMAGE).with_rect(found),
                crate::marker::TTL,
            );
        }
    };
    if name == "click_image" {
        let frame = capture_region(gui, display.as_ref(), found)?;
        gui.locate(
            &needle,
            &frame,
            &LocateOptions {
                confidence,
                ..Default::default()
            },
        )?;
        check()?;
        active(&window)?;
        if window.visible_bounds()? != bounds {
            return Err(Error::InvalidArgument("window moved; retry recognition"));
        }
        if let Some(display) = &display {
            gui.move_to_display(display, point)?;
            check()?;
            active(&window)?;
            display.validate()?;
            if window.visible_bounds()? != bounds || gui.position()? != point {
                return Err(Error::InvalidArgument(
                    "target or cursor moved before click; retry recognition",
                ));
            }
            // Click time: nothing in front may show at or receive the point.
            require_points_shown(&window, &[point], COVERED_IMAGE)?;
            mark();
            gui.click_checked(point, 1, Duration::ZERO, autogui::MouseButton::Left, |_| {
                check()?;
                active(&window)
            })?;
        } else {
            require_points_shown(&window, &[point], COVERED_IMAGE)?;
            mark();
            gui.click_xy(point.x, point.y)?;
        }
    }
    Ok(text(
        json!({"rect":rect(found),"center":{"x":point.x,"y":point.y},"clicked":name=="click_image","display":a.display,"coordinates":"windows desktop physical pixels"}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::search_area;
    use autogui::Rect;

    #[test]
    fn region_must_fit_on_every_poll() {
        let visible = Rect::new(-100, 5, 160, 130);
        let wanted = Rect::new(-100, 5, 30, 60);
        assert_eq!(search_area(visible, None).unwrap(), visible);
        assert_eq!(search_area(visible, Some(wanted)).unwrap(), wanted);
        for moved in [Rect::new(-99, 5, 160, 130), Rect::new(-100, 5, 160, 59)] {
            assert!(search_area(moved, Some(wanted)).is_err());
        }
    }

    #[test]
    fn malformed_region_fails_before_file_access() {
        for tool in ["locate", "click_image"] {
            for bad in [
                json!({"left":0,"top":0,"width":0,"height":1}),
                json!({"left":i32::MAX,"top":0,"width":1,"height":1}),
            ] {
                let r = call(
                    &mut Session::default(),
                    tool,
                    json!({"target":"w","template":"bad","region":bad}),
                    &|| Ok(()),
                );
                assert!(
                    matches!(r,Err(Error::InvalidArgument(msg)) if msg.starts_with("search region"))
                );
            }
        }
    }
}
