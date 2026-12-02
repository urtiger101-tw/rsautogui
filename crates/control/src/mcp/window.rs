//! Window tools: `windows_list`, `window_wait`, `app_launch`,
//! `window_control` and `window_to_display`.
use super::session::{Session, decode, rect, text};
use crate::commands::{display as display_command, window as window_command};
use crate::desktop;
use autogui::{Error, Result, Window};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    title: Option<String>,
    process: Option<String>,
    foreground: Option<bool>,
    titled_only: Option<bool>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowWait {
    title: Option<String>,
    process: Option<String>,
    state: String,
    timeout: Option<f64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppLaunch {
    path: String,
    args: Option<Vec<String>>,
    cwd: Option<String>,
    wait_title: Option<String>,
    timeout: Option<f64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DisplayMove {
    target: String,
    display: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Control {
    target: String,
    action: String,
    x: Option<i32>,
    y: Option<i32>,
    width: Option<i32>,
    height: Option<i32>,
}

/// The JSON description of one window (title, rect and state flags).
pub(super) fn info(window: &Window) -> Result<Value> {
    Ok(
        json!({"hwnd":window.hwnd().to_string(),"title":window.title()?,"rect":rect(window.box_rect()?),
        "active":window.is_active()?,"minimized":window.is_minimized()?,"maximized":window.is_maximized()?}),
    )
}

fn window_filter(
    title: Option<String>,
    process: Option<String>,
    foreground: bool,
    titled_only: bool,
) -> Result<desktop::WindowFilter> {
    if title.as_ref().is_some_and(|t| t.chars().count() > 256)
        || process.as_ref().is_some_and(|p| p.chars().count() > 260)
    {
        return Err(Error::InvalidArgument("title/process filter is too long"));
    }
    Ok(desktop::WindowFilter {
        title,
        process,
        foreground,
        titled_only,
    })
}

fn wait_timeout(timeout: Option<f64>, default: f64) -> Result<Duration> {
    let timeout = timeout.unwrap_or(default);
    if !(0.0..=30.0).contains(&timeout) {
        return Err(Error::InvalidArgument("timeout must be 0..30 seconds"));
    }
    Ok(Duration::from_secs_f64(timeout))
}

/// Runs one window tool.
pub(super) fn call(
    session: &mut Session,
    name: &str,
    args: Value,
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    match name {
        "windows_list" => windows_list(session, args, check),
        "window_wait" => window_wait(session, args, check),
        "app_launch" => app_launch(session, args, check),
        "window_control" => window_control(session, args, check),
        "window_to_display" => window_to_display(session, args, check),
        _ => Err(Error::InvalidArgument("unknown tool")),
    }
}

fn window_to_display(
    session: &mut Session,
    args: Value,
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    let a: DisplayMove = decode(args)?;
    let display = session.display(&a.display)?;
    let window = session.target(&a.target)?;
    let previous = info(&window)?;
    check()?;
    display_command::move_window(&window, &display, check)?;
    check()?;
    Ok(text(
        json!({"target":a.target,"display":a.display,"previous":previous,"current":info(&window)?}),
    ))
}

fn windows_list(
    session: &mut Session,
    args: Value,
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    let a: List = decode(args)?;
    let filter = window_filter(
        a.title,
        a.process,
        a.foreground.unwrap_or(false),
        a.titled_only.unwrap_or(false),
    )?;
    check()?;
    let windows = desktop::list(session.gui()?, &filter)?;
    let results = session.register(windows, check)?;
    Ok(text(
        json!({"windows":results,"coordinates":"windows desktop physical pixels; origin at primary top-left"}),
    ))
}

fn window_wait(
    session: &mut Session,
    args: Value,
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    let a: WindowWait = decode(args)?;
    let state = desktop::WaitState::parse(&a.state)?;
    let timeout = wait_timeout(a.timeout, 5.0)?;
    if a.title.as_deref().is_none_or(str::is_empty)
        && a.process.as_deref().is_none_or(str::is_empty)
    {
        return Err(Error::InvalidArgument("window_wait needs title or process"));
    }
    let filter = window_filter(a.title, a.process, false, false)?;
    let start = Instant::now();
    let windows = desktop::wait(session.gui()?, &filter, state, timeout, check)?;
    let results = session.register(windows, check)?;
    Ok(text(
        json!({"state":a.state,"elapsed_ms":start.elapsed().as_millis() as u64,"windows":results,"note":"targets refreshed; previous targets are invalid"}),
    ))
}

fn app_launch(session: &mut Session, args: Value, check: &dyn Fn() -> Result<()>) -> Result<Value> {
    let a: AppLaunch = decode(args)?;
    let timeout = wait_timeout(a.timeout, 10.0)?;
    if a.wait_title.as_deref().is_some_and(|t| t.trim().is_empty()) {
        return Err(Error::InvalidArgument("wait_title must not be empty"));
    }
    let launch = desktop::Launch {
        path: a.path,
        args: a.args.unwrap_or_default(),
        cwd: a.cwd,
    };
    check()?;
    let pid = desktop::launch(&launch)?;
    let Some(title) = a.wait_title else {
        return Ok(text(
            json!({"pid":pid,"note":"process started; use window_wait or windows_list to find its window"}),
        ));
    };
    let filter = window_filter(Some(title), None, false, false)?;
    let windows = desktop::wait(
        session.gui()?,
        &filter,
        desktop::WaitState::Present,
        timeout,
        check,
    )
    // Keep the variant/kind so describe() adds the matching hint once.
    .map_err(|e| match e {
        Error::Io(e) => Error::Io(std::io::Error::new(
            e.kind(),
            format!("process {pid} started, but {e}"),
        )),
        e => e,
    })?;
    let results = session.register(windows, check)?;
    Ok(text(
        json!({"pid":pid,"windows":results,"note":"targets refreshed; window may belong to a different process than pid"}),
    ))
}

fn window_control(
    session: &mut Session,
    args: Value,
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    let a: Control = decode(args)?;
    let pair = match a.action.as_str() {
        "move" if a.width.is_none() && a.height.is_none() => Some((
            a.x.ok_or(Error::InvalidArgument("x required"))?,
            a.y.ok_or(Error::InvalidArgument("y required"))?,
        )),
        "resize" if a.x.is_none() && a.y.is_none() => Some((
            a.width.ok_or(Error::InvalidArgument("width required"))?,
            a.height.ok_or(Error::InvalidArgument("height required"))?,
        )),
        _ if a.x.is_none() && a.y.is_none() && a.width.is_none() && a.height.is_none() => None,
        _ => return Err(Error::InvalidArgument("coordinates do not match action")),
    };
    let window = session.target(&a.target)?;
    check()?;
    window_command::apply(&window, &a.action, pair)?;
    if a.action == "close" {
        Ok(text(
            json!({"close_requested":true,"note":"WM_CLOSE posted; app may request confirmation or remain open"}),
        ))
    } else {
        Ok(text(info(&window)?))
    }
}
