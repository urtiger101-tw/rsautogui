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
    let window = session.target(&a.target)?;
    check()?;
    window.activate()?;
    let show = session.marker_on();
    let gui = session.gui()?;
    let (found, bounds) = locate_target(
        gui,
        &window,
        &needle,
        confidence,
        Duration::from_secs_f64(timeout),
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
