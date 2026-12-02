//! Win32 implementation of window control (Windows only).

use std::time::Duration;

use crate::dpi::DpiGuard;
use crate::error::{Error, Result};
use crate::types::Rect;
use crate::window::{Window, WindowSettings};
use std::time::Instant;
use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, RECT, SetLastError};
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetForegroundWindow, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, HWND_TOP, IsIconic, IsWindow, IsWindowVisible,
    IsZoomed, PostMessageW, SW_HIDE, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW,
    SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos,
    ShowWindowAsync, WM_CLOSE,
};

fn from_hwnd(hwnd: HWND) -> Result<Window> {
    let mut process_id = 0;
    // SAFETY: GetWindowThreadProcessId tolerates any HWND value (it returns 0
    // for invalid handles) and `process_id` is a live, writable u32 local.
    let thread_id = unsafe { GetWindowThreadProcessId(hwnd, &mut process_id) };
    if thread_id == 0 || process_id == 0 {
        return Err(Error::WindowNotFound);
    }
    Ok(Window {
        hwnd: hwnd as isize,
        process_id,
        thread_id,
        settings: WindowSettings::default(),
    })
}

fn ensure_window(window: &Window) -> Result<HWND> {
    let hwnd = window.hwnd as HWND;
    // SAFETY: IsWindow only validates the handle value and accepts any HWND,
    // including stale ones; it dereferences no caller memory.
    if hwnd.is_null() || unsafe { IsWindow(hwnd) } == 0 {
        return Err(Error::WindowNotFound);
    }
    let mut process_id = 0;
    // SAFETY: any HWND value is accepted (0 is returned for invalid handles)
    // and `process_id` is a live, writable u32 local.
    let thread_id = unsafe { GetWindowThreadProcessId(hwnd, &mut process_id) };
    if process_id != window.process_id || thread_id != window.thread_id {
        return Err(Error::WindowNotFound);
    }
    Ok(hwnd)
}

fn api_error(window: &Window, operation: &str) -> Error {
    let error = std::io::Error::last_os_error();
    if ensure_window(window).is_err() {
        Error::WindowNotFound
    } else {
        Error::Input(format!("{operation}: {error}"))
    }
}

pub fn title(window: &Window) -> Result<String> {
    let hwnd = ensure_window(window)?;
    // SAFETY: SetLastError only writes this thread's last-error slot.
    unsafe {
        SetLastError(0);
    }
    // SAFETY: GetWindowTextLengthW takes the HWND by value and fails cleanly
    // (returning 0 and setting last-error) if it has become invalid.
    let length = unsafe { GetWindowTextLengthW(hwnd) };
    // SAFETY: GetLastError only reads this thread's last-error slot.
    if length == 0 && unsafe { GetLastError() } != 0 {
        return Err(api_error(window, "GetWindowTextLengthW"));
    }
    let mut buffer = vec![0u16; length.max(0) as usize + 1];
    // SAFETY: SetLastError only writes this thread's last-error slot.
    unsafe {
        SetLastError(0);
    }
    // SAFETY: `buffer` is a live allocation of exactly `buffer.len()` u16s and
    // GetWindowTextW writes at most that many units, including the terminator.
    let read = unsafe { GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    if read == 0 {
        // SAFETY: GetLastError only reads this thread's last-error slot.
        if unsafe { GetLastError() } != 0 {
            return Err(api_error(window, "GetWindowTextW"));
        }
        ensure_window(window)?;
    }
    Ok(String::from_utf16_lossy(&buffer[..read.max(0) as usize]))
}

/// Reads the window rectangle without entering a [`DpiGuard`] or re-validating
/// the handle. Callers must already hold a DPI guard (so the result is in
/// physical pixels) and have checked the handle themselves. Returns `None`
/// when GetWindowRect fails; the thread's last-error value is left untouched
/// for the caller to report.
fn rect_raw(hwnd: HWND) -> Option<Rect> {
    let mut rect = RECT::default();
    // SAFETY: `rect` is a live, writable RECT local; GetWindowRect accepts any
    // HWND value and fails cleanly for invalid handles.
    if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
        return None;
    }
    Some(Rect::new(
        rect.left,
        rect.top,
        rect.right.saturating_sub(rect.left),
        rect.bottom.saturating_sub(rect.top),
    ))
}

pub fn rect(window: &Window) -> Result<Rect> {
    let _dpi = DpiGuard::enter()?;
    let hwnd = ensure_window(window)?;
    rect_raw(hwnd).ok_or_else(|| api_error(window, "GetWindowRect"))
}

pub fn is_minimized(window: &Window) -> Result<bool> {
    let hwnd = ensure_window(window)?;
    // SAFETY: IsIconic takes the HWND by value and returns 0 for invalid handles.
    Ok(unsafe { IsIconic(hwnd) } != 0)
}
pub fn is_maximized(window: &Window) -> Result<bool> {
    let hwnd = ensure_window(window)?;
    // SAFETY: IsZoomed takes the HWND by value and returns 0 for invalid handles.
    Ok(unsafe { IsZoomed(hwnd) } != 0)
}
pub fn is_active(window: &Window) -> Result<bool> {
    let hwnd = ensure_window(window)?;
    // SAFETY: GetForegroundWindow has no arguments and only returns a handle value.
    Ok(unsafe { GetForegroundWindow() } == hwnd)
}

fn wait_state(
    window: &Window,
    operation: &str,
    mut done: impl FnMut(HWND) -> Result<bool>,
) -> Result<()> {
    let start = Instant::now();
    loop {
        // Honours both the Ctrl+Alt+F12 stop chord and the corner fail-safe
        // on every poll, so the up-to-500 ms wait can be interrupted.
        check_failsafe(&window.settings)?;
        if done(ensure_window(window)?)? {
            return Ok(());
        }
        if start.elapsed() >= Duration::from_millis(500) {
            return Err(Error::Input(format!(
                "{operation}: requested window state was not reached within 500 ms"
            )));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn ensure_restored(window: &Window) -> Result<()> {
    if is_minimized(window)? {
        restore(window)?;
    }
    if is_maximized(window)? {
        restore(window)?;
    }
    Ok(())
}

/// Requests the foreground for `hwnd`. When Windows refuses because of the
/// foreground lock (a long-lived process that neither owns the foreground
/// nor received the last input event), retries while attached to the
/// foreground thread's input queue (SPEC §2). Returns `false` when the
/// request is still refused, for example when the foreground window is
/// elevated; the caller confirms that the foreground actually changed.
fn set_foreground(hwnd: HWND) -> bool {
    // SAFETY: SetForegroundWindow takes the HWND by value and fails cleanly
    // (returning 0) for invalid handles or when activation is refused.
    if unsafe { SetForegroundWindow(hwnd) } != 0 {
        return true;
    }
    // SAFETY: GetForegroundWindow has no arguments and only returns a handle value.
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.is_null() {
        return false;
    }
    // SAFETY: GetWindowThreadProcessId accepts any HWND and a null process-id
    // pointer; GetCurrentThreadId has no arguments.
    let (owner, current) = unsafe {
        (
            GetWindowThreadProcessId(foreground, std::ptr::null_mut()),
            GetCurrentThreadId(),
        )
    };
    if owner == 0 || owner == current {
        return false;
    }
    // SAFETY: AttachThreadInput takes thread ids by value and fails cleanly
    // (returning 0) when either thread is gone or UIPI forbids the attach.
    if unsafe { AttachThreadInput(current, owner, 1) } == 0 {
        return false;
    }
    // While attached, SetForegroundWindow is normally still refused, but
    // BringWindowToTop activates the window as the foreground thread would.
    // SAFETY: both calls take the HWND by value and fail cleanly (returning
    // 0) for invalid handles; the detach always runs, so the input queues
    // never stay shared after this function returns.
    unsafe {
        let granted = SetForegroundWindow(hwnd) != 0 || BringWindowToTop(hwnd) != 0;
        AttachThreadInput(current, owner, 0);
        granted
    }
}

pub fn activate(window: &Window) -> Result<()> {
    let hwnd = ensure_window(window)?;
    if is_minimized(window)? {
        restore(window)?;
    }
    // SAFETY: IsWindowVisible takes the HWND by value and returns 0 for invalid handles.
    if unsafe { IsWindowVisible(hwnd) } == 0 {
        show(window)?;
    }
    // SAFETY: GetForegroundWindow has no arguments and only returns a handle value.
    if unsafe { GetForegroundWindow() } == hwnd {
        return Ok(());
    }
    if !set_foreground(hwnd) {
        return Err(Error::PermissionDenied("SetForegroundWindow"));
    }
    // Cross-thread activation can be asynchronous; the return from
    // SetForegroundWindow alone is not evidence that keyboard focus arrived.
    match wait_state(window, "SetForegroundWindow", |hwnd| {
        // SAFETY: GetForegroundWindow has no arguments and only returns a handle value.
        Ok(unsafe { GetForegroundWindow() } == hwnd)
    }) {
        Err(Error::Input(_)) => Err(Error::PermissionDenied("SetForegroundWindow")),
        result => result,
    }
}
fn request_show(window: &Window, state: i32) -> Result<()> {
    let hwnd = ensure_window(window)?;
    // SAFETY: ShowWindowAsync takes the HWND and a SW_* constant by value; it
    // posts the request and fails cleanly for invalid handles.
    if unsafe { ShowWindowAsync(hwnd, state) } == 0 {
        return Err(api_error(window, "ShowWindowAsync"));
    }
    Ok(())
}

pub fn maximize(window: &Window) -> Result<()> {
    request_show(window, SW_MAXIMIZE)?;
    wait_state(window, "maximize", |hwnd| {
        // SAFETY: IsZoomed takes the HWND by value and returns 0 for invalid handles.
        Ok(unsafe { IsZoomed(hwnd) } != 0)
    })
}
pub fn minimize(window: &Window) -> Result<()> {
    request_show(window, SW_MINIMIZE)?;
    wait_state(window, "minimize", |hwnd| {
        // SAFETY: IsIconic takes the HWND by value and returns 0 for invalid handles.
        Ok(unsafe { IsIconic(hwnd) } != 0)
    })
}
pub fn restore(window: &Window) -> Result<()> {
    let was_minimized = is_minimized(window)?;
    request_show(window, SW_RESTORE)?;
    wait_state(window, "restore", |hwnd| {
        // SAFETY: IsIconic takes the HWND by value and returns 0 for invalid handles.
        let iconic = unsafe { IsIconic(hwnd) } != 0;
        // SAFETY: IsZoomed takes the HWND by value and returns 0 for invalid handles.
        let zoomed = unsafe { IsZoomed(hwnd) } != 0;
        // Unminimizing a previously maximized window restores maximization.
        Ok(!iconic && (was_minimized || !zoomed))
    })
}
pub fn close(window: &Window) -> Result<()> {
    let hwnd = ensure_window(window)?;
    // SAFETY: WM_CLOSE carries no pointer payload (wParam and lParam are 0),
    // and PostMessageW fails cleanly for invalid handles.
    if unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } == 0 {
        return Err(api_error(window, "PostMessageW(WM_CLOSE)"));
    }
    Ok(()) // A close request may be vetoed by the target application's save prompt.
}
pub fn hide(window: &Window) -> Result<()> {
    request_show(window, SW_HIDE)?;
    wait_state(window, "hide", |hwnd| {
        // SAFETY: IsWindowVisible takes the HWND by value and returns 0 for invalid handles.
        Ok(unsafe { IsWindowVisible(hwnd) } == 0)
    })
}
pub fn show(window: &Window) -> Result<()> {
    request_show(window, SW_SHOW)?;
    wait_state(window, "show", |hwnd| {
        // SAFETY: IsWindowVisible takes the HWND by value and returns 0 for invalid handles.
        Ok(unsafe { IsWindowVisible(hwnd) } != 0)
    })
}
pub fn move_to(window: &Window, left: i32, top: i32) -> Result<()> {
    let _dpi = DpiGuard::enter()?;
    ensure_restored(window)?;
    let current = rect(window)?;
    let hwnd = ensure_window(window)?;
    // SAFETY: all arguments are plain values (HWND_TOP is a sentinel handle,
    // ignored with SWP_NOZORDER); SetWindowPos fails cleanly for invalid handles.
    if unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOP,
            left,
            top,
            current.width,
            current.height,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        )
    } == 0
    {
        return Err(api_error(window, "SetWindowPos(move)"));
    }
    wait_state(window, "move", |_| {
        let current = rect(window)?;
        Ok(current.left == left && current.top == top)
    })
}
pub fn resize_to(window: &Window, width: i32, height: i32) -> Result<()> {
    if width <= 0 || height <= 0 {
        return Err(Error::InvalidArgument(
            "window width and height must be positive",
        ));
    }
    let _dpi = DpiGuard::enter()?;
    ensure_restored(window)?;
    let current = rect(window)?;
    let hwnd = ensure_window(window)?;
    // SAFETY: all arguments are plain values (HWND_TOP is a sentinel handle,
    // ignored with SWP_NOZORDER); SetWindowPos fails cleanly for invalid handles.
    if unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOP,
            current.left,
            current.top,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        )
    } == 0
    {
        return Err(api_error(window, "SetWindowPos(resize)"));
    }
    wait_state(
        window,
        "resize (application size constraints may apply)",
        |_| {
            let current = rect(window)?;
            Ok(current.width == width && current.height == height)
        },
    )
}

/// Safety check for every mutating window operation and each `wait_state`
/// poll: the Ctrl+Alt+F12 emergency stop chord first (when `stop_key` is set,
/// returning `Error::Stopped` like `AutoGui`), then the corner fail-safe.
pub fn check_failsafe(settings: &WindowSettings) -> Result<()> {
    crate::gui::check_stop_key(settings.stop_key)?;
    if settings.failsafe {
        let point = crate::dpi::cursor_position()?;
        if settings.failsafe_points.contains(&point) {
            return Err(Error::FailSafe(point));
        }
    }
    Ok(())
}

/// # Safety
///
/// Only called by `EnumWindows` from [`get_all_windows`], with `lparam`
/// pointing at a live `Vec<Window>` exclusively borrowed for the call, and
/// with a [`DpiGuard`] already held on this thread.
unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
    // SAFETY: IsWindowVisible takes the HWND by value and returns 0 for invalid handles.
    if unsafe { IsWindowVisible(hwnd) } == 0 {
        return 1;
    }
    // `from_hwnd` already validated the handle via GetWindowThreadProcessId and
    // the caller holds the DPI guard, so use `rect_raw` instead of `rect`.
    match from_hwnd(hwnd) {
        Ok(window) if rect_raw(hwnd).is_some_and(|rect| rect.width > 0 && rect.height > 0) => {
            // SAFETY: `lparam` is the `&mut Vec<Window>` passed by
            // `get_all_windows`, which stays alive and is not otherwise
            // accessed for the duration of the synchronous EnumWindows call.
            unsafe { &mut *(lparam as *mut Vec<Window>) }.push(window);
        }
        _ => {}
    }
    1
}
pub fn get_all_windows() -> Result<Vec<Window>> {
    let _dpi = DpiGuard::enter()?;
    let mut windows = Vec::<Window>::new();
    // SAFETY: `enum_proc` matches WNDENUMPROC, and the LPARAM is a pointer to
    // `windows`, which outlives the synchronous EnumWindows call and is not
    // touched by this function until EnumWindows returns.
    if unsafe { EnumWindows(Some(enum_proc), &mut windows as *mut _ as LPARAM) } == 0 {
        return Err(Error::Input(format!(
            "EnumWindows: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(windows)
}
pub fn get_active_window() -> Result<Option<Window>> {
    // SAFETY: GetForegroundWindow has no arguments and only returns a handle value.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return Ok(None);
    }
    match from_hwnd(hwnd) {
        Ok(window) => Ok(Some(window)),
        Err(Error::WindowNotFound) => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SetWindowTextW, WS_OVERLAPPED,
    };

    struct OwnedWindow(HWND);
    impl Drop for OwnedWindow {
        fn drop(&mut self) {
            // SAFETY: the handle was created by this test thread and is
            // destroyed exactly once, here.
            unsafe {
                DestroyWindow(self.0);
            }
        }
    }

    #[test]
    fn owned_hidden_window_queries_and_stale_handle_errors() {
        // Hidden window on this test thread; no input or foreground changes.
        let _dpi = DpiGuard::enter().unwrap();
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let title: Vec<u16> = "AutoGui hidden fixture\0".encode_utf16().collect();
        // SAFETY: `class` and `title` are NUL-terminated UTF-16 buffers that
        // outlive the call; null parent, menu, instance and param are allowed.
        let native = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPED,
                40,
                50,
                320,
                200,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        assert!(!native.is_null());
        let owned = OwnedWindow(native);
        let window = from_hwnd(native).unwrap();
        assert_eq!(window.title().unwrap(), "AutoGui hidden fixture");
        assert_eq!(window.box_rect().unwrap(), Rect::new(40, 50, 320, 200));
        assert_eq!(rect_raw(native), Some(Rect::new(40, 50, 320, 200)));
        // SAFETY: `native` is a live window owned by this thread and the
        // one-element array is a NUL-terminated empty string.
        assert_ne!(unsafe { SetWindowTextW(native, [0u16].as_ptr()) }, 0);
        assert_eq!(window.title().unwrap(), "");
        let mut wrong_identity = window.clone();
        wrong_identity.process_id = wrong_identity.process_id.wrapping_add(1);
        assert!(matches!(wrong_identity.title(), Err(Error::WindowNotFound)));
        drop(owned);
        assert!(matches!(window.title(), Err(Error::WindowNotFound)));
        assert!(matches!(window.box_rect(), Err(Error::WindowNotFound)));
        assert_eq!(rect_raw(native), None);
    }

    #[test]
    fn check_failsafe_with_everything_disabled_is_ok() {
        // Neither the keyboard nor the cursor is polled when both are off.
        let settings = WindowSettings {
            failsafe: false,
            stop_key: false,
            ..WindowSettings::default()
        };
        assert!(check_failsafe(&settings).is_ok());
    }
}
