use super::*;
use crate::mcp::errors::report;
use crate::mcp::keyboard::validate_keys;
use autogui::Screenshot;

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

#[test]
fn stopped_result_trips_the_session_latch() {
    let mut s = session();
    // The guarded path of a state-changing tool reports Error::Stopped, as
    // AutoGui::before_action does when it sees the chord before the 30 ms
    // poller sampled it.
    let first = s.call(
        "screensaver",
        json!({"action":"pause","seconds":5}),
        &|| Err(Error::Stopped),
    );
    assert!(matches!(first, Err(Error::Stopped)), "{first:?}");
    assert!(s.stop.tripped(), "a stopped result must trip the latch");
    assert!(!s.marker_on());
    // Later input is refused with `stopped` before its own arguments are read.
    let next = s.call("type_text", json!({"target":"w1-0","text":"x"}), &|| Ok(()));
    assert!(matches!(next, Err(Error::Stopped)), "{next:?}");
    // Observation still runs.
    let list = s.call("windows_list", json!({"bogus":1}), &|| Ok(()));
    assert!(!matches!(list, Err(Error::Stopped)), "{list:?}");
}

#[test]
fn wait_change_preserves_the_capture_proof() {
    let mut s = session();
    // Fails on the unlisted target; the proof must survive either way.
    let _ = s.call("wait_change", json!({"target":"w1-0","timeout":0}), &|| {
        Ok(())
    });
    assert!(s.capture.is_some(), "wait_change consumed the proof");
    let _ = s.call("wait_change", json!({"bogus":1}), &|| Ok(()));
    assert!(s.capture.is_some());
}

#[test]
fn locate_refuses_non_local_template_paths_before_file_access() {
    if !cfg!(windows) {
        return;
    }
    for name in ["locate", "click_image"] {
        // Device and relative paths only, so a regression can never reach
        // the network; UNC forms are tested on desktop::local_drive_path.
        for template in [r"\\.\NUL", r"\\?\C:\Windows\win.ini", "ok.png", r"x\ok.png"] {
            let mut s = session();
            let result = s.call(
                name,
                json!({"target":"w1-0","template":template,"exact":true}),
                &|| Ok(()),
            );
            assert!(
                matches!(result, Err(Error::InvalidArgument(m)) if m.contains("local image path")),
                "{name} {template}: {result:?}"
            );
            assert!(s.gui.is_none());
        }
    }
}

#[test]
fn delegate_resume_is_refused_but_status_runs() {
    let latch = StopLatch::new();
    let resume = json!({"action":"resume"});
    let status = json!({"action":"status"});
    // Outside a delegate resume stays read-only (also after the stop).
    assert!(matches!(
        admit("screensaver", &resume, &latch, false),
        Ok(true)
    ));
    // Inside, it would end a pause another session owns.
    assert!(matches!(
        admit("screensaver", &resume, &latch, true),
        Err(Error::PermissionDenied(m)) if m.contains("AUTOGUI_VISION_CHILD")
    ));
    assert!(matches!(
        admit("screensaver", &status, &latch, true),
        Ok(true)
    ));
    latch.trip();
    assert!(matches!(
        admit("screensaver", &resume, &latch, false),
        Ok(true)
    ));
    assert!(matches!(
        admit("screensaver", &resume, &latch, true),
        Err(Error::Stopped)
    ));
    assert!(matches!(
        admit("screensaver", &status, &latch, true),
        Ok(true)
    ));
}

#[test]
fn delegate_allows_only_observing_calls() {
    let latch = StopLatch::new();
    let allowed = [
        ("windows_list", json!({})),
        ("display_capture", json!({"display":"d1-0"})),
        ("ui_snapshot", json!({"target":"w1-0"})),
        ("wait_change", json!({"target":"w1-0"})),
        (
            "window_control",
            json!({"target":"w1-0","action":"inspect"}),
        ),
        ("window_find", json!({"app":"chrome","activate":false})),
        (
            "window_find",
            json!({"app":"chrome","hint":"x","activate":false,"select_tab":false,"search_tabs":true,"ask_model":false}),
        ),
        (
            "window_find",
            json!({"app":"blender","activate":false,"wait":5,"dismiss_startup":false}),
        ),
        (
            "run",
            json!({"steps":[{"tool":"windows_list"},
                {"tool":"window_control","arguments":{"target":"w1-0","action":"inspect"}},
                {"tool":"window_find","arguments":{"app":"x","activate":false}},
                {"tool":"wait_change","arguments":{"target":"w1-0"}}]}),
        ),
    ];
    for (name, args) in &allowed {
        assert!(admit(name, args, &latch, true).is_ok(), "{name} {args}");
    }
    let refused = [
        ("capture", json!({"target":"w1-0"})),
        ("click_at", json!({})),
        ("type_text", json!({})),
        ("paste_text", json!({})),
        ("hotkey", json!({})),
        ("app_launch", json!({})),
        ("vision_ask", json!({})),
        ("ui_click", json!({})),
        ("ui_set_value", json!({})),
        ("locate", json!({})),
        ("click_image", json!({})),
        ("window_to_display", json!({})),
        ("screensaver", json!({"action":"pause"})),
        ("screensaver", json!({"action":"stop"})),
        (
            "window_control",
            json!({"target":"w1-0","action":"activate"}),
        ),
        ("window_control", json!({"target":"w1-0","action":"close"})),
        ("window_control", json!({"target":"w1-0"})),
        ("window_find", json!({"app":"chrome"})),
        ("window_find", json!({"app":"chrome","activate":true})),
        ("window_find", json!({"app":"chrome","activate":"false"})),
        (
            "window_find",
            json!({"app":"chrome","activate":false,"select_tab":true}),
        ),
        (
            "window_find",
            json!({"app":"chrome","activate":false,"ask_model":true}),
        ),
        (
            "window_find",
            json!({"app":"blender","activate":false,"dismiss_startup":true}),
        ),
        (
            "run",
            json!({"steps":[{"tool":"windows_list"},{"tool":"capture"}]}),
        ),
        (
            "run",
            json!({"steps":[{"tool":"window_find","arguments":{"app":"x"}}]}),
        ),
        ("run", json!({"steps":{"tool":"windows_list"}})),
        ("run", json!({"steps":[]})),
        ("run", json!({"steps":[{"tool":"windows_list"}],"extra":1})),
        ("bogus_tool", json!({})),
    ];
    for (name, args) in &refused {
        assert!(
            matches!(
                admit(name, args, &latch, true),
                Err(Error::PermissionDenied(_))
            ),
            "{name} {args}"
        );
        // Outside a delegate the same calls are not refused here.
        assert!(admit(name, args, &latch, false).is_ok(), "{name} {args}");
    }
    // The stop latch still applies to the delegate's allowed non-read-only calls.
    latch.trip();
    let find = json!({"app":"chrome","activate":false});
    assert!(matches!(
        admit("window_find", &find, &latch, true),
        Err(Error::Stopped)
    ));
    assert!(matches!(
        admit("windows_list", &json!({}), &latch, true),
        Ok(true)
    ));
}
