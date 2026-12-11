use super::IDLE;
use crate::marker::Marker;
use marker_window::create_marker;
use notice::create_notice;
use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontW, GetDC, GetTextExtentPoint32W, ReleaseDC, SelectObject,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, MSG, PostMessageW,
    RegisterClassExW, SetWindowDisplayAffinity, TranslateMessage, WDA_EXCLUDEFROMCAPTURE, WM_APP,
    WNDCLASSEXW, WNDPROC, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

mod marker_window;
mod notice;

const SHOW: u32 = WM_APP;
const HIDE: u32 = WM_APP + 1;
/// Sent to the marker window: show the pending marker.
const MARK: u32 = WM_APP + 2;

const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

struct Shared {
    epoch: Instant,
    /// Milliseconds after `epoch` of the latest touch, plus one; 0 = none.
    last: AtomicU64,
    hwnd: AtomicIsize,
    /// The action marker window; 0 until created (or if it cannot be).
    marker_hwnd: AtomicIsize,
    /// The latest marker not yet shown, with the time it expires.
    pending: Mutex<Option<(Marker, Instant)>>,
}

static SHARED: OnceLock<Shared> = OnceLock::new();

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// A poisoned lock only means another thread panicked while holding it;
/// the `Option` inside is still valid.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn touch() {
    let mut fresh = false;
    let shared = SHARED.get_or_init(|| {
        fresh = true;
        Shared {
            epoch: Instant::now(),
            last: AtomicU64::new(0),
            hwnd: AtomicIsize::new(0),
            marker_hwnd: AtomicIsize::new(0),
            pending: Mutex::new(None),
        }
    });
    if fresh {
        // Started once, after SHARED is set. If the window cannot be
        // created the notice is simply absent and input is unaffected.
        let _ = std::thread::Builder::new()
            .name("autogui-overlay".into())
            .spawn(run);
    }
    let now = u64::try_from(shared.epoch.elapsed().as_millis()).unwrap_or(u64::MAX - 1);
    shared.last.store(now + 1, Ordering::Release);
    post(&shared.hwnd, SHOW);
}

/// Shows `marker` for `ttl`, replacing any marker still on screen. A
/// no-op until [`touch`] started the overlay thread (the overlay setting
/// is off) or when the marker window could not be created.
pub(crate) fn mark(marker: Marker, ttl: Duration) {
    let Some(shared) = SHARED.get() else {
        return;
    };
    let now = Instant::now();
    let deadline = now.checked_add(ttl).unwrap_or(now);
    *lock(&shared.pending) = Some((marker, deadline));
    // SeqCst pairs with the store in `create_marker`: either this sees
    // the window, or the window creation sees the pending marker.
    post_seq(&shared.marker_hwnd, MARK);
}

pub(crate) fn hide() {
    if let Some(shared) = SHARED.get() {
        shared.last.store(0, Ordering::Release);
        lock(&shared.pending).take();
        post(&shared.hwnd, HIDE);
        post_seq(&shared.marker_hwnd, HIDE);
    }
}

pub(crate) fn is_overlay(hwnd: isize) -> bool {
    hwnd != 0
        && SHARED.get().is_some_and(|s| {
            s.hwnd.load(Ordering::Acquire) == hwnd || s.marker_hwnd.load(Ordering::SeqCst) == hwnd
        })
}

fn post(hwnd: &AtomicIsize, message: u32) {
    send(hwnd.load(Ordering::Acquire), message);
}

fn post_seq(hwnd: &AtomicIsize, message: u32) {
    send(hwnd.load(Ordering::SeqCst), message);
}

fn send(hwnd: isize, message: u32) {
    if hwnd != 0 {
        // SAFETY: posting to a window owned by another thread is allowed;
        // a stale handle only makes the call fail.
        unsafe { PostMessageW(hwnd as HWND, message, 0, 0) };
    }
}

fn recent(shared: &Shared) -> bool {
    let last = shared.last.load(Ordering::Acquire);
    let now = u64::try_from(shared.epoch.elapsed().as_millis()).unwrap_or(u64::MAX - 1) + 1;
    last != 0 && now.saturating_sub(last) < IDLE.as_millis() as u64
}

fn font(height: i32, weight: i32) -> *mut c_void {
    let face = wide("Segoe UI");
    // SAFETY: plain GDI object creation; the face name outlives the call.
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            0,
            face.as_ptr(),
        )
    }
}

fn extent(hwnd: HWND, font: *mut c_void, text: &[u16]) -> (i32, i32) {
    // SAFETY: the DC is released before returning; `text` is valid.
    unsafe {
        let dc = GetDC(hwnd);
        let old = SelectObject(dc, font as _);
        let mut size = windows_sys::Win32::Foundation::SIZE { cx: 0, cy: 0 };
        GetTextExtentPoint32W(
            dc,
            text.as_ptr(),
            text.len().saturating_sub(1) as i32,
            &mut size,
        );
        SelectObject(dc, old);
        ReleaseDC(hwnd, dc);
        (size.cx, size.cy)
    }
}

/// Registers `class` and creates a hidden click-through, no-activate,
/// topmost popup for it.
fn create(instance: HINSTANCE, class: &str, procedure: WNDPROC) -> Option<HWND> {
    let class = wide(class);
    let title = wide("");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: procedure,
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class.as_ptr(),
        hIconSm: std::ptr::null_mut(),
    };
    // SAFETY: Win32 class registration and window creation on this
    // thread; every pointer passed lives for the duration of its call.
    unsafe {
        if RegisterClassExW(&wc) == 0 {
            return None;
        }
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        (!hwnd.is_null()).then_some(hwnd)
    }
}

/// Keeps `hwnd` out of every screenshot (Windows 10 2004+). Without that
/// guarantee it would corrupt captures, template matching and
/// wait_change, so the window is destroyed instead.
fn exclude_from_capture(hwnd: HWND) -> Option<HWND> {
    // SAFETY: the window belongs to this thread.
    unsafe {
        if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0 {
            DestroyWindow(hwnd);
            return None;
        }
    }
    Some(hwnd)
}

/// The overlay thread: creates both windows, then pumps messages forever.
fn run() {
    // SAFETY: sets this thread's own DPI awareness; reads this module's
    // handle.
    let instance = unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        GetModuleHandleW(std::ptr::null())
    };
    let notice = create_notice(instance);
    let marker = create_marker(instance);
    if notice.is_none() && marker.is_none() {
        return;
    }
    // SAFETY: a standard message loop for this thread's windows; `msg`
    // lives across every call.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
