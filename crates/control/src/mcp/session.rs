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
    /// Ctrl+Alt+F12 latch for this connection (SPEC §19).
    stop: StopLatch,
    /// UI Automation client and element refs (`mcp/ui.rs`).
    pub(super) ui: super::ui::UiState,
    /// Nesting depth of `call`; above zero while `run` executes its steps.
    /// Only [`DepthGuard`] changes it.
    depth: u32,
    /// The overlay setting as read by the latest `call`; the action marker
    /// follows it (SPEC §22).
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
    /// log (SPEC §22) around [`dispatch`](Self::dispatch); `run` steps come
    /// back through here, so each step is logged on its own.
    pub fn call(
        &mut self,
        name: &str,
        args: Value,
        check: &dyn Fn() -> Result<()>,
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
        let result = DepthGuard::enter(self).dispatch(name, args, check);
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
    ) -> Result<Value> {
        // Once the stop chord was seen, input stays refused until restart.
        self.stop.arm();
        let latch = self.stop.clone();
        // `screensaver status` only reads and `resume` restores the user's
        // settings; pause and stop change the desktop, so they stay refused.
        let read_only = READ_ONLY_AFTER_STOP.contains(&name)
            || (name == "screensaver"
                && matches!(
                    args.get("action").and_then(Value::as_str),
                    Some("status" | "resume")
                ));
        if !read_only {
            latch.check()?;
            // A vision delegate (SPEC §23) may look but never drive the desktop.
            if crate::vision::inside_delegate() {
                return Err(Error::PermissionDenied(
                    "autogui runs inside a vision delegate (AUTOGUI_VISION_CHILD=1); only read-only tools are allowed",
                ));
            }
        }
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
            "capture" | "display_capture" => super::capture::call(self, name, args, check),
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
mod tests {
    use super::*;
    use crate::mcp::errors::{describe, report};
    use crate::mcp::keyboard::validate_keys;
    use autogui::{Point, Screenshot};

    #[test]
    fn depth_guard_restores_depth_after_panic() {
        let mut s = Session::default();
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut outer = DepthGuard::enter(&mut s);
            assert_eq!(outer.depth, 1);
            let inner = DepthGuard::enter(&mut outer);
            assert_eq!(inner.depth, 2);
            panic!("tool panicked inside a run step");
        }));
        assert!(caught.is_err());
        assert_eq!(s.depth, 0, "unwinding must restore the depth");
        // A later top-level call is not misjudged as a `run` step.
        assert!(s.call("bogus_tool", json!({}), &|| Ok(())).is_err());
        assert_eq!(s.depth, 0);
        assert_eq!(DepthGuard::enter(&mut s).depth, 1);
        assert_eq!(s.depth, 0);
    }

    #[test]
    fn marker_follows_overlay_setting_and_stop() {
        let mut s = Session::default();
        assert!(!s.marker_on());
        s.marker_on = true;
        assert!(s.marker_on());
        // Unit tests read the overlay setting as off; every call re-reads it.
        assert!(s.call("bogus_tool", json!({}), &|| Ok(())).is_err());
        assert!(!s.marker_on());
        s.marker_on = true;
        s.stop.trip();
        assert!(!s.marker_on(), "no marker after the emergency stop");
    }

    fn session() -> Session {
        Session {
            capture: Some(CaptureProof {
                id: "c1".into(),
                target: Some("w1-0".into()),
                display: None,
                bounds: Rect::new(10, 10, 20, 20),
                region: Rect::new(10, 10, 20, 20),
                frame: Screenshot::solid(20, 20, autogui::Rgb::new(1, 2, 3)),
                image: (20, 20),
                taken: Instant::now(),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn invalid_pointer_attempts_consume_latest_capture_without_input() {
        for (name, args) in [
            (
                "click_at",
                json!({"target":"w2-0","capture_id":"c1","x":1,"y":1}),
            ),
            (
                "click_at",
                json!({"target":"w1-0","capture_id":"c0","x":1,"y":1}),
            ),
            (
                "click_at",
                json!({"target":"w1-0","capture_id":"c1","x":20,"y":1}),
            ),
            (
                "click_at",
                json!({"target":"w1-0","capture_id":"c1","x":1,"y":1,"extra":true}),
            ),
            (
                "scroll",
                json!({"target":"w1-0","capture_id":"c1","x":1,"y":1,"clicks":0}),
            ),
            (
                "scroll",
                json!({"target":"w1-0","capture_id":"c1","x":1,"y":1,"clicks":101}),
            ),
            (
                "click_at",
                json!({"target":"w1-0","capture_id":"c1","x":1,"y":1,"button":"back"}),
            ),
            (
                "click_at",
                json!({"target":"w1-0","capture_id":"c1","x":1,"y":1,"clicks":0}),
            ),
            (
                "click_at",
                json!({"target":"w1-0","capture_id":"c1","x":1,"y":1,"clicks":4}),
            ),
            (
                "click_at",
                json!({"display":"d1-0","capture_id":"c1","x":1,"y":1}),
            ),
            (
                "click_at",
                json!({"target":"w1-0","display":"d1-0","capture_id":"c1","x":1,"y":1}),
            ),
            ("click_at", json!({"capture_id":"c1","x":1,"y":1})),
            (
                "pointer_move",
                json!({"target":"w1-0","capture_id":"c1","x":20,"y":1}),
            ),
            (
                "pointer_move",
                json!({"target":"w1-0","capture_id":"c1","x":1,"y":1,"button":"left"}),
            ),
            (
                "drag",
                json!({"target":"w1-0","capture_id":"c1","x":1,"y":1,"to_x":20,"to_y":1}),
            ),
            (
                "drag",
                json!({"target":"w1-0","capture_id":"c1","x":1,"y":1,"to_x":1,"to_y":-1}),
            ),
            (
                "drag",
                json!({"target":"w1-0","capture_id":"c1","x":1,"y":1,"to_x":2,"to_y":2,"duration_ms":5001}),
            ),
            (
                "drag",
                json!({"target":"w1-0","capture_id":"c1","x":1,"y":1,"to_x":2,"to_y":2,"button":"x"}),
            ),
            // Valid arguments, but the target was never listed in this session.
            (
                "drag",
                json!({"target":"w1-0","capture_id":"c1","x":1,"y":1,"to_x":2,"to_y":2}),
            ),
        ] {
            let mut s = session();
            assert!(s.call(name, args.clone(), &|| Ok(())).is_err());
            assert!(s.capture.is_none());
            assert!(s.gui.is_none());
            assert!(matches!(
                s.call(name, args, &|| Ok(())),
                Err(Error::InvalidArgument(_))
            ));
        }
    }

    #[test]
    fn other_tool_calls_invalidate_capture_even_if_arguments_fail() {
        for name in [
            "windows_list",
            "displays_list",
            "capture",
            "display_capture",
            "window_control",
            "window_to_display",
            "locate",
            "click_image",
            "type_text",
            "paste_text",
            "hotkey",
            "window_wait",
            "app_launch",
        ] {
            let mut s = session();
            assert!(s.call(name, json!({"extra":true}), &|| Ok(())).is_err());
            assert!(s.capture.is_none());
            assert!(s.gui.is_none());
        }
    }

    #[test]
    fn drag_path_and_paste_reject_bad_arguments_without_input() {
        let many: Vec<Value> = (0..257).map(|i| json!({"x":i%10+1,"y":1})).collect();
        for (name, args) in [
            (
                "drag_path",
                json!({"target":"w1-0","capture_id":"c1","points":[{"x":1,"y":1}]}),
            ),
            (
                "drag_path",
                json!({"target":"w1-0","capture_id":"c1","points":many}),
            ),
            (
                "drag_path",
                json!({"target":"w1-0","capture_id":"c1","points":[{"x":1,"y":1},{"x":2,"y":2,"z":3}]}),
            ),
            (
                "drag_path",
                json!({"target":"w1-0","capture_id":"c1","points":[{"x":1,"y":1},{"x":2,"y":2}],"duration_ms":10001}),
            ),
            (
                "drag_path",
                json!({"target":"w1-0","capture_id":"c1","points":[{"x":1,"y":1},{"x":2,"y":2}],"button":"x"}),
            ),
            // Valid arguments, but the target was never listed in this session.
            (
                "drag_path",
                json!({"target":"w1-0","capture_id":"c1","points":[{"x":1,"y":1},{"x":2,"y":2}]}),
            ),
            (
                "paste_text",
                json!({"target":"w1-0","text":"a".repeat(20_001)}),
            ),
            (
                "paste_text",
                json!({"target":"w1-0","text":"hi","extra":true}),
            ),
            // Valid arguments, but the target was never listed in this session.
            ("paste_text", json!({"target":"w1-0","text":"hi"})),
        ] {
            let mut s = session();
            assert!(s.call(name, args, &|| Ok(())).is_err(), "{name} accepted");
            assert!(s.capture.is_none());
            assert!(s.gui.is_none());
        }
    }

    #[test]
    fn stop_latch_refuses_input_tools_but_not_observation() {
        let mut s = session();
        s.stop.trip();
        for name in [
            "click_at",
            "type_text",
            "hotkey",
            "run",
            "ui_click",
            "paste_text",
        ] {
            let result = s.call(name, json!({}), &|| Ok(()));
            assert!(matches!(result, Err(Error::Stopped)), "{name}: {result:?}");
            assert!(s.gui.is_none());
        }
        for action in ["pause", "stop"] {
            let result = s.call("screensaver", json!({"action":action}), &|| Ok(()));
            assert!(
                matches!(result, Err(Error::Stopped)),
                "{action}: {result:?}"
            );
        }
        // Observation, screensaver status and resume still run (here they
        // fail on their own bad arguments instead).
        let result = s.call("windows_list", json!({"bogus":1}), &|| Ok(()));
        assert!(!matches!(result, Err(Error::Stopped)));
        for action in ["status", "resume"] {
            let args = json!({"action":action,"bogus":1});
            let result = s.call("screensaver", args, &|| Ok(()));
            assert!(
                !matches!(result, Err(Error::Stopped)),
                "{action}: {result:?}"
            );
        }
    }

    #[test]
    fn readiness_queries_preserve_the_proof() {
        for name in ["cursor_position", "session_status"] {
            let mut s = session();
            // Outcome depends on the desktop; the proof must survive either way.
            let _ = s.call(name, json!({}), &|| Ok(()));
            assert!(s.capture.is_some(), "{name} consumed the proof");
            let mut s = session();
            assert!(s.call(name, json!({"extra":true}), &|| Ok(())).is_err());
            assert!(s.capture.is_some());
        }
    }

    fn display_session() -> Session {
        let mut s = session();
        if let Some(proof) = s.capture.as_mut() {
            proof.target = None;
            proof.display = Some("d1-0".into());
        }
        s
    }

    #[test]
    fn display_proof_requires_matching_display_key() {
        for args in [
            json!({"display":"d1-1","capture_id":"c1","x":1,"y":1}),
            json!({"target":"w1-0","capture_id":"c1","x":1,"y":1}),
            json!({"display":"d1-0","target":"w1-0","capture_id":"c1","x":1,"y":1}),
            // Matching key, but no display was listed in this session.
            json!({"display":"d1-0","capture_id":"c1","x":1,"y":1}),
        ] {
            let mut s = display_session();
            assert!(matches!(
                s.call("click_at", args, &|| Ok(())),
                Err(Error::InvalidArgument(_))
            ));
            assert!(s.capture.is_none());
            assert!(s.gui.is_none());
        }
    }

    #[test]
    fn hotkey_validates_keys_and_presses_before_focus() {
        let mut s = session();
        let unknown = s.call(
            "hotkey",
            json!({"target":"w1-0","keys":["ctrl","notakey"]}),
            &|| Ok(()),
        );
        assert!(matches!(
            unknown,
            Err(Error::InvalidArgument("unknown key"))
        ));
        assert!(s.gui.is_none());
        for presses in [0, 51] {
            let mut s = session();
            let result = s.call(
                "hotkey",
                json!({"target":"w1-0","keys":["enter"],"presses":presses}),
                &|| Ok(()),
            );
            assert!(matches!(
                result,
                Err(Error::InvalidArgument("presses must be 1..50"))
            ));
            assert!(s.gui.is_none());
        }
        // Valid keys pass validation and reach the (unlisted) target lookup.
        let mut s = session();
        let stale = s.call(
            "hotkey",
            json!({"target":"w1-0","keys":["ctrl","a"],"presses":50}),
            &|| Ok(()),
        );
        assert!(matches!(stale, Err(Error::InvalidArgument(m)) if m.contains("stale target")));
        assert!(validate_keys(&["ctrl", "shift", "esc"]).is_ok());
        for chord in [
            &["ctrl", "alt", "f12"][..],
            &["F12", "Control", "altright"][..],
            &["ctrlleft", "shift", "alt", "f12"][..],
        ] {
            assert!(
                matches!(validate_keys(chord), Err(Error::InvalidArgument(m)) if m.contains("emergency stop")),
                "{chord:?}"
            );
        }
        assert!(validate_keys(&["ctrl", "f12"]).is_ok());
    }

    #[test]
    fn window_wait_and_launch_reject_bad_arguments_without_backend() {
        for (name, args) in [
            ("window_wait", json!({"title":"x","state":"gone"})),
            (
                "window_wait",
                json!({"title":"x","state":"present","timeout":31}),
            ),
            ("window_wait", json!({"state":"present"})),
            (
                "window_wait",
                json!({"title":"","process":"","state":"absent"}),
            ),
            ("windows_list", json!({"process":"x".repeat(261)})),
            ("app_launch", json!({"path":"C:\\x.exe","timeout":-1})),
            ("app_launch", json!({"path":"C:\\x.exe","wait_title":" "})),
            (
                "app_launch",
                json!({"path":"C:\\x.exe","args":"not-an-array"}),
            ),
        ] {
            let mut s = session();
            assert!(
                matches!(
                    s.call(name, args.clone(), &|| Ok(())),
                    Err(Error::InvalidArgument(_)) | Err(Error::Io(_))
                ),
                "{name} {args}"
            );
            assert!(s.gui.is_none());
        }
        let mut s = Session::default();
        let result = s.call("app_launch", json!({"path":"notepad.exe"}), &|| Ok(()));
        if desktop::launch_allowed() {
            assert!(matches!(result, Err(Error::InvalidArgument(_))));
        } else {
            assert!(
                matches!(result, Err(Error::PermissionDenied(m)) if m.contains("AUTOGUI_ALLOW_LAUNCH"))
            );
        }
        assert!(s.gui.is_none());
    }

    #[test]
    fn cancellation_stops_windows_list_before_backend() {
        let mut s = session();
        let cancelled = || Err(crate::mcp::errors::cancelled());
        let error = s
            .call("windows_list", json!({"title":"x"}), &cancelled)
            .unwrap_err();
        assert_eq!(report(&error).code, autogui_protocol::ErrorCode::Cancelled);
        assert!(s.gui.is_none());
    }

    #[test]
    fn describe_adds_recovery_hints_per_variant() {
        let cases: Vec<(Error, &str)> = vec![
            (Error::WindowNotFound, "windows_list"),
            (
                Error::PermissionDenied("SetForegroundWindow"),
                "display_capture",
            ),
            (
                Error::PermissionDenied("target window lost foreground focus"),
                "capture",
            ),
            (
                Error::PermissionDenied("app_launch disabled; set AUTOGUI_ALLOW_LAUNCH=1"),
                "AUTOGUI_ALLOW_LAUNCH=1 to allow",
            ),
            (Error::PermissionDenied("other"), "integrity"),
            (Error::FailSafe(Point::new(0, 0)), "corner"),
            (Error::ImageNotFound, "scale"),
            (Error::UnsupportedPlatform, "Windows"),
            (Error::FeatureDisabled("opencv"), "feature"),
            (Error::Input("enigo".into()), "session_status"),
            (Error::Screenshot("dxgi".into()), "session_status"),
            (
                Error::Io(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "timed out waiting for window state",
                )),
                "raise timeout",
            ),
        ];
        for (error, hint) in cases {
            let text = describe(&error);
            assert!(text.starts_with(&error.to_string()), "{text}");
            assert!(text.contains("Hint: "), "{text}");
            assert!(text.contains(hint), "{text}");
        }
        // Typed cancellation: the clean inner message, then the hint.
        assert_eq!(
            describe(&crate::mcp::errors::cancelled()),
            "request cancelled or client disconnected. Hint: request was cancelled or the client disconnected; no further input was sent"
        );
        for error in [
            Error::InvalidArgument("capture expired; capture again"),
            Error::Io(std::io::Error::other("disk")),
        ] {
            assert_eq!(describe(&error), error.to_string());
        }
    }

    #[test]
    fn errors_carry_stable_codes_and_retryability() {
        let cases: Vec<(Error, &str, bool)> = vec![
            (Error::WindowNotFound, "window_not_found", false),
            (Error::ImageNotFound, "image_not_found", true),
            (Error::FailSafe(Point::new(0, 0)), "fail_safe", true),
            (
                Error::PermissionDenied("SetForegroundWindow"),
                "permission_denied",
                true,
            ),
            (
                Error::PermissionDenied("app_launch disabled; set AUTOGUI_ALLOW_LAUNCH=1"),
                "permission_denied",
                false,
            ),
            (
                Error::InvalidArgument("x required"),
                "invalid_argument",
                false,
            ),
            (
                Error::InvalidArgument("window moved during capture; retry"),
                "invalid_argument",
                true,
            ),
            (
                crate::mcp::errors::invalid_arguments("unknown field"),
                "invalid_argument",
                false,
            ),
            (Error::Input("enigo".into()), "input_failed", true),
            (Error::Screenshot("dxgi".into()), "capture_failed", true),
            (Error::UnsupportedPlatform, "unsupported", false),
            (Error::FeatureDisabled("opencv"), "unsupported", false),
            (
                Error::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, "late")),
                "timeout",
                true,
            ),
            (crate::mcp::errors::cancelled(), "cancelled", true),
            // Wording alone never means cancellation.
            (
                Error::Input("request cancelled or client disconnected".into()),
                "input_failed",
                true,
            ),
            (
                Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, "gone")),
                "not_found",
                false,
            ),
            (Error::Io(std::io::Error::other("disk")), "internal", false),
        ];
        for (error, code, retryable) in cases {
            let r = crate::mcp::errors::result(&error);
            assert_eq!(r["isError"], true);
            let s = &r["structuredContent"];
            assert_eq!(s["code"], code, "{error}");
            assert_eq!(s["retryable"], retryable, "{error}");
            // Typed I/O markers report their inner text without "io: ".
            let message = error.to_string();
            let expected = match &error {
                Error::Io(e)
                    if autogui_protocol::is_cancellation(e)
                        || e.kind() == std::io::ErrorKind::InvalidInput =>
                {
                    e.to_string()
                }
                _ => message,
            };
            assert_eq!(s["message"], expected);
            assert_eq!(r["content"][0]["text"], describe(&error));
            assert_eq!(s["hint"].is_string(), !report(&error).hint.is_empty());
        }
    }

    #[test]
    fn handler_returns_tool_errors_as_results() {
        let mut s = Session::default();
        let r = autogui_protocol::Handler::call(
            &mut s,
            "type_text",
            json!({"target":"never","text":"x","extra":1}),
            &|| Ok(()),
        )
        .unwrap();
        assert_eq!(r["isError"], true);
        assert_eq!(r["structuredContent"]["code"], "invalid_argument");
        assert!(s.gui.is_none());
    }

    #[test]
    fn argument_decode_errors_are_clean_invalid_arguments() {
        let mut s = Session::default();
        let error = s
            .call("windows_list", json!({"bogus":1}), &|| Ok(()))
            .unwrap_err();
        let e = report(&error);
        assert_eq!(e.code, autogui_protocol::ErrorCode::InvalidArgument);
        assert!(!e.retryable);
        assert!(
            e.message
                .starts_with("invalid tool arguments: unknown field"),
            "{}",
            e.message
        );
        assert!(!e.message.contains("input backend") && !e.message.contains("io:"));
        assert!(e.hint.contains("inputSchema"));
        assert!(s.gui.is_none());
    }
}
