use super::{DisplayFact, Facts, Probe, uniform};
use autogui::{AutoGui, Display, Rect, Result};
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::System::RemoteDesktop::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, SM_REMOTESESSION,
};

#[allow(non_upper_case_globals)] // windows-sys keeps Win32 constant names.
fn state_name(state: WTS_CONNECTSTATE_CLASS) -> &'static str {
    match state {
        WTSActive => "active",
        WTSConnected => "connected",
        WTSConnectQuery => "connect-query",
        WTSShadow => "shadow",
        WTSDisconnected => "disconnected",
        WTSIdle => "idle",
        WTSListen => "listen",
        WTSReset => "reset",
        WTSDown => "down",
        WTSInit => "init",
        _ => "unknown",
    }
}

/// Connect state and lock flag from WTSSessionInfoEx (Windows 8+ semantics).
fn session_info(session: u32) -> (Option<&'static str>, Option<bool>) {
    let mut buffer: windows_sys::core::PWSTR = std::ptr::null_mut();
    let mut bytes = 0;
    // SAFETY: WTS_CURRENT_SERVER_HANDLE is the documented local-server pseudo-handle;
    // `buffer` and `bytes` are live writable out-slots. On success the system-allocated
    // buffer is freed with WTSFreeMemory below.
    let ok = unsafe {
        WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            session,
            WTSSessionInfoEx,
            &mut buffer,
            &mut bytes,
        )
    };
    if ok == 0 || buffer.is_null() {
        return (None, None);
    }
    let result = if bytes as usize >= size_of::<WTSINFOEXW>() {
        // SAFETY: `buffer` is non-null and the system reported `bytes` >= size_of::<WTSINFOEXW>(),
        // so it holds a full WTSINFOEXW; it is not freed until after the last read below.
        let info = unsafe { &*(buffer as *const WTSINFOEXW) };
        if info.Level == 1 {
            // SAFETY: the `Level == 1` check above makes WTSInfoExLevel1 the active
            // union variant.
            let level = unsafe { info.Data.WTSInfoExLevel1 };
            let locked = match level.SessionFlags as u32 {
                WTS_SESSIONSTATE_LOCK => Some(true),
                WTS_SESSIONSTATE_UNLOCK => Some(false),
                _ => None,
            };
            (Some(state_name(level.SessionState)), locked)
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };
    // SAFETY: `buffer` is the non-null allocation returned by
    // WTSQuerySessionInformationW, freed exactly once; `result` holds only copied values.
    unsafe { WTSFreeMemory(buffer.cast()) };
    result
}

fn probe(displays: &[Display]) -> Probe {
    let Some(display) = displays.iter().find(|d| d.is_primary()) else {
        return Probe::Failed("no primary display".into());
    };
    let b = display.bounds();
    let side = 64.min(b.width).min(b.height);
    let region = Rect::new(
        b.left + (b.width - side) / 2,
        b.top + (b.height - side) / 2,
        side,
        side,
    );
    let frame = AutoGui::new().and_then(|mut gui| {
        gui.settings_mut().pause = std::time::Duration::ZERO;
        gui.screenshot_display_region(display, region)
    });
    match frame {
        Ok(frame) => Probe::Captured {
            uniform: uniform(&frame.pixels),
        },
        Err(error) => Probe::Failed(error.to_string()),
    }
}

pub(super) fn gather() -> Result<Facts> {
    let mut session = 0;
    // SAFETY: `session` is a live writable u32 out-slot for the current process id.
    let session_id =
        (unsafe { ProcessIdToSessionId(std::process::id(), &mut session) } != 0).then_some(session);
    // SAFETY: takes no arguments and only reads the active console session id.
    let console = unsafe { WTSGetActiveConsoleSessionId() };
    let (connect_state, locked) = session_id.map(session_info).unwrap_or((None, None));
    let mut point = POINT::default();
    let displays = Display::all();
    let capture = displays.as_ref().ok().map(|d| probe(d));
    Ok(Facts {
        session_id,
        console_session_id: (console != u32::MAX).then_some(console),
        // SAFETY: GetSystemMetrics takes a plain integer index and no pointers.
        remote: unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0,
        connect_state,
        locked,
        input_desktop: super::super::screensaver::input_desktop().map_err(|e| e.to_string()),
        // SAFETY: `point` is a live, writable POINT for the duration of the call.
        cursor: unsafe { GetCursorPos(&mut point) } != 0,
        displays: displays
            .map(|all| {
                all.iter()
                    .map(|d| DisplayFact {
                        name: d.name().to_string(),
                        bounds: d.bounds(),
                        primary: d.is_primary(),
                    })
                    .collect()
            })
            .map_err(|e| e.to_string()),
        capture,
    })
}
