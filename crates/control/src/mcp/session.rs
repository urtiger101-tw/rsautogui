use super::errors::{invalid_arguments, result as error_result};
use super::input::CaptureProof;
use crate::commands::session;
use crate::desktop;
use autogui::{AutoGui, Display, Error, Rect, Result, Window, stop::StopLatch};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::time::{Duration, Instant};

/// A successful result: the object as JSON text (for older clients and
/// people reading transcripts) and as `structuredContent` (matching the
/// tool's `outputSchema`). The server drops `structuredContent` for clients
/// that negotiated a protocol older than 2025-06-18.
pub(super) fn text(value: Value) -> Value {
    json!({"content":[{"type":"text","text":value.to_string()}],"structuredContent":value,"isError":false})
}
pub(super) fn rect(rect: Rect) -> Value {
    json!({"left":rect.left,"top":rect.top,"width":rect.width,"height":rect.height})
}
fn display_info(display: &Display) -> Value {
    json!({"device_name":display.name(),"friendly_name":display.friendly_name(),"id":display.id(),"rect":rect(display.bounds()),"primary":display.is_primary(),"coordinates":"windows desktop physical pixels"})
}
pub(super) fn decode<T: for<'a> Deserialize<'a>>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(invalid_arguments)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Default)]
pub struct Session {
    gui: Option<AutoGui>,
    targets: HashMap<String, Window>,
    generation: u64,
    displays: HashMap<String, Display>,
    display_generation: u64,
    capture_generation: u64,
    /// The latest unused capture proof (`mcp/capture.rs`, `mcp/pointer.rs`).
    pub(super) capture: Option<CaptureProof>,
    /// Screensaver pause owned by this session (`mcp/screensaver.rs`).
    pub(super) pause: Option<super::screensaver::PauseLease>,
    /// Ctrl+Alt+F12 latch for this connection.
    stop: StopLatch,
    /// UI Automation client and element refs (`mcp/ui.rs`).
    pub(super) ui: super::ui::UiState,
    /// Processes whose startup screen `window_find` already closed.
    pub(super) startup_dismissed: std::collections::HashSet<u32>,
    /// Nesting depth of `call`; above zero while `run` executes its steps.
    /// Only [`DepthGuard`] changes it.
    depth: u32,
    /// The overlay setting as read by the latest `call`; the action marker
    /// follows it.
    marker_on: bool,
    /// Hides the on-screen notice when the connection ends.
    _notice: NoticeGuard,
}

#[derive(Default)]
struct NoticeGuard;

impl Drop for NoticeGuard {
    fn drop(&mut self) {
        crate::overlay::hide();
    }
}

/// Counts one level of `call` nesting for as long as it lives. It borrows
/// the session mutably and derefs to it, so the guarded work runs through
/// the guard; `Drop` restores the depth on return and also while a panic
/// unwinds (the runtime DLL catches panics and keeps the thread-local
/// session), so a panicking tool never leaves later calls marked `in_run`.
struct DepthGuard<'a>(&'a mut Session);

impl<'a> DepthGuard<'a> {
    fn enter(session: &'a mut Session) -> Self {
        session.depth = session.depth.saturating_add(1);
        Self(session)
    }
}
impl Deref for DepthGuard<'_> {
    type Target = Session;
    fn deref(&self) -> &Session {
        self.0
    }
}
impl DerefMut for DepthGuard<'_> {
    fn deref_mut(&mut self) -> &mut Session {
        self.0
    }
}
impl Drop for DepthGuard<'_> {
    fn drop(&mut self) {
        self.0.depth = self.0.depth.saturating_sub(1);
    }
}

/// Tools that never send input or change windows; they keep working after
/// the emergency stop so the agent can still observe and report.
const READ_ONLY_AFTER_STOP: &[&str] = &[
    "session_status",
    "displays_list",
    "display_capture",
    "windows_list",
    "cursor_position",
    "window_wait",
    "ui_snapshot",
    "ui_wait",
    "wait_change",
];

const DELEGATE_REFUSED: &str = "autogui runs inside a vision delegate (AUTOGUI_VISION_CHILD=1); only read-only tools are allowed";

/// Whether a call may run inside a vision delegate: the
/// read-only tools above, `screensaver status`, and calls that only observe
/// because of their arguments: `window_control` `inspect`, `window_find`
/// with `activate:false` (so no tab is selected and no startup screen is
/// closed) and without `ask_model`,
/// and a `run` whose steps all pass this test. `capture` stays refused: it
/// activates its target window.
fn delegate_allowed(name: &str, args: &Value) -> bool {
    let arg = |key: &str| args.get(key);
    READ_ONLY_AFTER_STOP.contains(&name)
        || match name {
            "screensaver" => arg("action").and_then(Value::as_str) == Some("status"),
            "window_control" => arg("action").and_then(Value::as_str) == Some("inspect"),
            "window_find" => {
                arg("activate") == Some(&Value::Bool(false))
                    && arg("select_tab").is_none_or(|v| v == &Value::Bool(false))
                    && arg("ask_model").is_none_or(|v| v == &Value::Bool(false))
                    && arg("dismiss_startup").is_none_or(|v| v == &Value::Bool(false))
            }
            "run" => super::batch::all_steps(args, &delegate_allowed),
            _ => false,
        }
}

/// Refuses a call that the emergency stop or a vision delegate forbids.
/// Returns whether the call is read-only, i.e. keeps working after the stop.
/// `screensaver status` only reads and `resume` restores the user's
/// settings; pause and stop change the desktop, so they stay refused. Inside
/// a delegate `resume` is not read-only either: it would end a pause that
/// another session owns.
fn admit(name: &str, args: &Value, latch: &StopLatch, inside_delegate: bool) -> Result<bool> {
    let read_only = READ_ONLY_AFTER_STOP.contains(&name)
        || (name == "screensaver"
            && match args.get("action").and_then(Value::as_str) {
                Some("status") => true,
                Some("resume") => !inside_delegate,
                _ => false,
            });
    if !read_only {
        latch.check()?;
    }
    // A vision delegate may look but never drive the desktop.
    if inside_delegate && !delegate_allowed(name, args) {
        return Err(Error::PermissionDenied(DELEGATE_REFUSED));
    }
    Ok(read_only)
}

impl Session {
    /// Whether input tools should show the action marker: the overlay
    /// setting is on and the emergency stop has not tripped. Read it before
    /// [`gui`](Self::gui) borrows the session.
    pub(super) fn marker_on(&self) -> bool {
        self.marker_on && !self.stop.tripped()
    }
    pub(super) fn gui(&mut self) -> Result<&mut AutoGui> {
        if !cfg!(windows) {
            return Err(Error::UnsupportedPlatform);
        }
        if !cfg!(feature = "os") {
            return Err(Error::FeatureDisabled("os"));
        }
        if self.gui.is_none() {
            let mut gui = AutoGui::new()?;
            gui.settings_mut().pause = Duration::from_millis(25);
            self.gui = Some(gui);
        }
        self.gui
            .as_mut()
            .ok_or(Error::Input("backend unavailable".into()))
    }
    pub(super) fn target(&self, key: &str) -> Result<Window> {
        let window = self.targets.get(key).ok_or(Error::InvalidArgument(
            "unknown/stale target; call windows_list again",
        ))?;
        window.title()?; // validates captured HWND plus originating process/thread identity
        Ok(window.clone())
    }
    /// Replaces all window targets with a new generation, like windows_list.
    pub(super) fn register(
        &mut self,
        mut windows: Vec<Window>,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Vec<Value>> {
        // The "Computer use! Don't move!" notice is never a target.
        windows.retain(|w| !crate::overlay::is_overlay(w.hwnd()));
        if windows.len() > 512 {
            return Err(Error::InvalidArgument("over 512 windows; filter by title"));
        }
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(Error::InvalidArgument("restart session"))?;
        self.targets.clear();
        let mut results = Vec::new();
        for (index, window) in windows.into_iter().enumerate() {
            check()?;
            let mut detail = match super::window::info(&window) {
                Ok(v) => v,
                Err(Error::WindowNotFound) => continue,
                Err(e) => return Err(e),
            };
            let process = desktop::process_info(window.hwnd());
            detail["pid"] = json!(process.as_ref().map(|p| p.0));
            detail["process"] = json!(
                process
                    .as_ref()
                    .map(|p| { p.1.rsplit(['\\', '/']).next().unwrap_or(&p.1).to_owned() })
            );
            detail["class"] = json!(desktop::class_name(window.hwnd()));
            let key = format!("w{}-{index}", self.generation);
            detail["target"] = json!(key);
            self.targets.insert(key, window);
            results.push(detail);
        }
        Ok(results)
    }
    pub(super) fn display(&self, key: &str) -> Result<Display> {
        let display = self.displays.get(key).ok_or(Error::InvalidArgument(
            "unknown/stale display; call displays_list again",
        ))?;
        display.validate()?;
        Ok(display.clone())
    }
    /// The next single-use capture id (`c1`, `c2`, ...).
    pub(super) fn next_capture_id(&mut self) -> Result<String> {
        self.capture_generation = self
            .capture_generation
            .checked_add(1)
            .ok_or(Error::InvalidArgument("restart session"))?;
        Ok(format!("c{}", self.capture_generation))
    }
    /// Runs one MCP tool. Shows the on-screen notice and writes the action
    /// log around [`dispatch`](Self::dispatch); `run` steps come
    /// back through here, so each step is logged on its own.
    pub fn call(
        &mut self,
        name: &str,
        args: Value,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Value> {
        self.call_with_output(name, args, check, true)
    }

    /// Batch steps still take the normal logging, safety and cancellation path.
    pub(super) fn call_with_output(
        &mut self,
        name: &str,
        args: Value,
        check: &dyn Fn() -> Result<()>,
        include_image: bool,
    ) -> Result<Value> {
        let started = Instant::now();
        let config = crate::user_config::load();
        self.marker_on = config.overlay;
        if config.overlay && !self.stop.tripped() {
            crate::overlay::touch();
        }
        let logged = config.action_log.then(|| {
            let window = args
                .get("target")
                .and_then(Value::as_str)
                .and_then(|key| self.targets.get(key))
                .and_then(|w| w.title().ok());
            (window, crate::action_log::redact_tool_args(name, &args))
        });
        let in_run = self.depth > 0;
        let result = DepthGuard::enter(self).dispatch(name, args, check, include_image);
        // A tool that saw the chord itself (AutoGui::before_action, a guarded
        // check) reports `stopped` before the poller may have sampled it;
        // latch it so later input stays refused.
        if matches!(result, Err(Error::Stopped)) {
            self.stop.trip();
        }
        if self.stop.tripped() {
            crate::overlay::hide();
        }
        if let Some((window, args)) = logged {
            crate::action_log::record_tool(name, window, args, &result, started.elapsed(), in_run);
        }
        result
    }

    fn dispatch(
        &mut self,
        name: &str,
        args: Value,
        check: &dyn Fn() -> Result<()>,
        include_image: bool,
    ) -> Result<Value> {
        // Once the stop chord was seen, input stays refused until restart.
        self.stop.arm();
        let latch = self.stop.clone();
        let read_only = admit(name, &args, &latch, crate::vision::inside_delegate())?;
        let guarded = || {
            latch.check()?;
            check()
        };
        let check: &dyn Fn() -> Result<()> = if read_only { check } else { &guarded };
        // Readiness queries preserve the proof; calls that can change focus,
        // pixels, targets or display references invalidate it even on failure.
        if !matches!(
            name,
            "click_at"
                | "scroll"
                | "pointer_move"
                | "drag"
                | "drag_path"
                | "cursor_position"
                | "session_status"
                | "wait_change"
                | "run"
        ) {
            self.capture = None;
        }
        match name {
            "displays_list" => self.displays_list(args, check),
            "session_status" => {
                let _: Empty = decode(args)?;
                check()?;
                let facts = session::gather()?;
                Ok(text(session::to_json(&facts, &session::assess(&facts))))
            }
            "cursor_position" => {
                let _: Empty = decode(args)?;
                check()?;
                let point = self.gui()?.position()?;
                Ok(text(
                    json!({"x":point.x,"y":point.y,"coordinates":"windows desktop physical pixels; origin at primary top-left"}),
                ))
            }
            "capture" | "display_capture" => {
                super::capture::call(self, name, args, check, include_image)
            }
            "windows_list" | "window_wait" | "app_launch" | "window_control"
            | "window_to_display" => super::window::call(self, name, args, check),
            "click_at" | "scroll" | "pointer_move" | "drag" | "drag_path" => {
                super::pointer::call(self, name, args, check)
            }
            "locate" | "click_image" => super::locate::call(self, name, args, check),
            "type_text" | "hotkey" => super::keyboard::call(self, name, args, check),
            "screensaver" => super::screensaver::call(self, args, check),
            "ui_snapshot" | "ui_click" | "ui_set_value" | "ui_wait" => {
                super::ui::call(self, name, args, check)
            }
            "wait_change" => super::change::call(self, name, args, check),
            "run" => super::batch::call(self, name, args, check),
            "paste_text" => super::paste::call(self, name, args, check),
            "window_find" => super::find::call(self, name, args, check),
            "vision_ask" => super::vision::call(self, name, args, check),
            _ => Err(Error::InvalidArgument("unknown tool")),
        }
    }

    /// `displays_list`: replaces all display references with a new generation.
    fn displays_list(&mut self, args: Value, check: &dyn Fn() -> Result<()>) -> Result<Value> {
        let _: Empty = decode(args)?;
        let displays = Display::all()?;
        self.display_generation = self
            .display_generation
            .checked_add(1)
            .ok_or(Error::InvalidArgument("restart session"))?;
        self.displays.clear();
        let mut results = Vec::new();
        for (index, display) in displays.into_iter().enumerate() {
            check()?;
            let key = format!("d{}-{index}", self.display_generation);
            let mut detail = display_info(&display);
            detail["display"] = json!(key);
            self.displays.insert(key, display);
            results.push(detail);
        }
        Ok(text(
            json!({"displays":results,"note":"Physical and IDD virtual monitors share the Windows input desktop. Re-enumerate after changing display topology."}),
        ))
    }
}

impl autogui_protocol::server::Handler for Session {
    fn call(
        &mut self,
        name: &str,
        args: Value,
        check: &dyn Fn() -> std::io::Result<()>,
    ) -> std::io::Result<Value> {
        // Tool failures are results (isError), not transport errors.
        Ok(self
            .call(name, args, &|| check().map_err(Error::Io))
            .unwrap_or_else(|e| error_result(&e)))
    }
}

#[cfg(test)]
mod tests;
