//! On-screen notice while an agent works (SPEC §22): a small,
//! semi-transparent, click-through window at the top centre of the primary
//! monitor that reads "Computer use! Don't move!" and names the emergency
//! stop chord.
//!
//! - It never takes focus or mouse input (`WS_EX_NOACTIVATE`,
//!   `WS_EX_TRANSPARENT`, `HTTRANSPARENT`), so foreground checks, clicks and
//!   `WindowFromPoint` hit-tests see the windows underneath.
//! - It is excluded from screen capture (`WDA_EXCLUDEFROMCAPTURE`), so
//!   screenshots, template matching and `wait_change` never see it.
//! - `windows_list` skips it ([`is_overlay`]).
//! - [`touch`] shows it for [`IDLE`] after the latest tool call; [`hide`]
//!   removes it at once (emergency stop, session end).
//! - [`mark`] shows the action marker (`crate::marker`) on a second
//!   window with the same click-through, no-focus and capture-excluded
//!   styles: a red ring at the input point, a short label, a drag polyline
//!   or an element frame. It lingers for the given time, then hides itself;
//!   [`hide`] and Ctrl+Alt+F12 remove it at once.
//!
//! One UI thread per process owns both windows; callers only update atomics
//! and post messages. Off Windows every function is a no-op.
#[cfg(not(windows))]
use crate::marker::Marker;
use std::time::Duration;

/// How long the notice stays after the latest tool call.
pub(crate) const IDLE: Duration = Duration::from_secs(15);

/// First line of the notice.
pub(crate) const HEADLINE: &str = "Computer use! Don't move!";

/// Second line of the notice: `AUTOGUI_LANG` when set (the CLI path),
/// otherwise the Windows display language (MCP servers have no flag).
pub(crate) fn subline() -> &'static str {
    let zh = if std::env::var_os("AUTOGUI_LANG").is_some() {
        crate::cli::lang::zh()
    } else {
        windows_ui_is_chinese()
    };
    if zh {
        "按 Ctrl+Alt+F12 緊急停止"
    } else {
        "Ctrl+Alt+F12 = emergency stop"
    }
}

#[cfg(windows)]
fn windows_ui_is_chinese() -> bool {
    // SAFETY: no arguments; returns the user's UI language id.
    let lang = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
    lang & 0x3ff == 0x04 // LANG_CHINESE
}

#[cfg(not(windows))]
fn windows_ui_is_chinese() -> bool {
    false
}

#[cfg(windows)]
pub(crate) use imp::{hide, is_overlay, mark, touch};

#[cfg(not(windows))]
pub(crate) fn touch() {}
#[cfg(not(windows))]
pub(crate) fn mark(_marker: Marker, _ttl: Duration) {}
#[cfg(not(windows))]
pub(crate) fn hide() {}
#[cfg(not(windows))]
pub(crate) fn is_overlay(_hwnd: isize) -> bool {
    false
}

#[cfg(windows)]
mod imp {
    use super::{HEADLINE, IDLE, subline};
    use crate::marker::{self, Layout, Marker};
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicI32, AtomicIsize, AtomicU64, Ordering};
    use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, CreateFontW, CreatePen, CreateRoundRectRgn, CreateSolidBrush, DT_CENTER,
        DT_NOPREFIX, DT_SINGLELINE, DT_TOP, DT_VCENTER, DeleteObject, DrawTextW, Ellipse, EndPaint,
        FillRect, FrameRgn, GetDC, GetMonitorInfoW, GetStockObject, GetTextExtentPoint32W,
        InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, NULL_BRUSH,
        PAINTSTRUCT, PS_SOLID, Polyline, Rectangle, ReleaseDC, RoundRect, SelectObject, SetBkMode,
        SetTextColor, SetWindowRgn, TRANSPARENT, UpdateWindow,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForWindow,
        MDT_EFFECTIVE_DPI, SetThreadDpiAwarenessContext,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
        GetMessageW, GetSystemMetrics, HTTRANSPARENT, HWND_TOPMOST, IsWindowVisible, KillTimer,
        LWA_ALPHA, LWA_COLORKEY, MA_NOACTIVATE, MSG, PostMessageW, RegisterClassExW, SM_CXSCREEN,
        SM_CYSCREEN, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity, SetWindowPos, ShowWindow,
        TranslateMessage, WDA_EXCLUDEFROMCAPTURE, WM_APP, WM_DPICHANGED, WM_MOUSEACTIVATE,
        WM_NCHITTEST, WM_PAINT, WM_TIMER, WNDCLASSEXW, WNDPROC, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    const SHOW: u32 = WM_APP;
    const HIDE: u32 = WM_APP + 1;
    /// Sent to the marker window: show the pending marker.
    const MARK: u32 = WM_APP + 2;
    const TICK_MS: u32 = 250;
    // About 44% opaque: half of the first 88%, so the desktop stays visible.
    const ALPHA: u8 = 112;
    // Calm "assistant at work" blue: an alarm palette (black/orange/yellow)
    // made people think the computer had failed.
    const BACKGROUND: u32 = rgb(37, 99, 235);
    const BORDER: u32 = rgb(147, 197, 253);
    const HEADLINE_COLOR: u32 = rgb(255, 255, 255);
    const SUBLINE_COLOR: u32 = rgb(219, 234, 254);

    // Action marker: magenta is the transparent colour key, so only the
    // ring, path, frame and label are drawn; the rest is see-through.
    const MARKER_TIMER: usize = 2;
    const MARKER_TICK_MS: u32 = 50;
    const MARKER_ALPHA: u8 = 230;
    const KEY: u32 = rgb(255, 0, 255);
    const RED: u32 = rgb(239, 68, 68);
    const WHITE: u32 = rgb(255, 255, 255);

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
                s.hwnd.load(Ordering::Acquire) == hwnd
                    || s.marker_hwnd.load(Ordering::SeqCst) == hwnd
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

    // GDI fonts and the headline height, set once by the overlay thread.
    static HEAD_FONT: AtomicIsize = AtomicIsize::new(0);
    static SUB_FONT: AtomicIsize = AtomicIsize::new(0);
    static HEAD_HEIGHT: AtomicI32 = AtomicI32::new(0);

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

    fn show(hwnd: HWND) {
        // SAFETY: the window belongs to this thread.
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    fn paint(hwnd: HWND) {
        // SAFETY: standard WM_PAINT handling on this thread's window; every
        // GDI object created here is deleted before returning.
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut client = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            GetClientRect(hwnd, &mut client);
            let background = CreateSolidBrush(BACKGROUND);
            FillRect(dc, &client, background);
            DeleteObject(background as _);
            let scale = GetDpiForWindow(hwnd).max(96) as i32;
            let radius = 14 * scale / 96;
            let edge =
                CreateRoundRectRgn(0, 0, client.right + 1, client.bottom + 1, radius, radius);
            let border = CreateSolidBrush(BORDER);
            let thickness = (2 * scale / 96).max(1);
            FrameRgn(dc, edge, border, thickness, thickness);
            DeleteObject(border as _);
            DeleteObject(edge as _);
            SetBkMode(dc, TRANSPARENT as _);
            let head_font = HEAD_FONT.load(Ordering::Relaxed) as *mut c_void;
            let sub_font = SUB_FONT.load(Ordering::Relaxed) as *mut c_void;
            let head_h = HEAD_HEIGHT.load(Ordering::Relaxed);
            let pad = 8 * scale / 96;
            let old = SelectObject(dc, head_font as _);
            SetTextColor(dc, HEADLINE_COLOR);
            let mut head = wide(HEADLINE);
            let mut rect = RECT {
                left: 0,
                top: pad,
                right: client.right,
                bottom: client.bottom,
            };
            DrawTextW(
                dc,
                head.as_mut_ptr(),
                -1,
                &mut rect,
                DT_CENTER | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(dc, sub_font as _);
            SetTextColor(dc, SUBLINE_COLOR);
            let mut sub = wide(subline());
            rect.top = pad + head_h + 2 * scale / 96;
            DrawTextW(
                dc,
                sub.as_mut_ptr(),
                -1,
                &mut rect,
                DT_CENTER | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(dc, old);
            EndPaint(hwnd, &ps);
        }
    }

    unsafe extern "system" fn proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_NCHITTEST => HTTRANSPARENT as LRESULT,
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_PAINT => {
                paint(hwnd);
                0
            }
            SHOW => {
                if SHARED.get().is_some_and(recent) {
                    show(hwnd);
                }
                0
            }
            HIDE => {
                // SAFETY: the window belongs to this thread.
                unsafe { ShowWindow(hwnd, SW_HIDE) };
                0
            }
            WM_TIMER => {
                // SAFETY: `hwnd` is the overlay window this procedure is dispatched for,
                // and the call is made on the owning thread.
                let visible = unsafe { IsWindowVisible(hwnd) } != 0;
                // The stop latch trips on its own thread; hide at once even
                // when no tool call is running.
                if autogui::stop::chord_down()
                    && let Some(shared) = SHARED.get()
                {
                    shared.last.store(0, Ordering::Release);
                }
                if SHARED.get().is_some_and(recent) {
                    // Re-assert topmost so later topmost windows do not cover it.
                    show(hwnd);
                } else if visible {
                    // SAFETY: the window belongs to this thread.
                    unsafe { ShowWindow(hwnd, SW_HIDE) };
                }
                0
            }
            // SAFETY: default handling for every other message.
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    /// The marker on screen: its layout, label and expiry. Only the overlay
    /// thread touches it; the lock is never held across a call that can
    /// dispatch messages to the marker window.
    struct Shown {
        layout: Layout,
        label: Vec<u16>,
        dpi: u32,
        deadline: Instant,
    }

    static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

    fn label_font(dpi: u32) -> *mut c_void {
        let dpi = dpi.max(96) as i32;
        font(13 * dpi / 96, 600)
    }

    /// The bounds and effective DPI of the monitor nearest `point`.
    fn monitor_at(x: i32, y: i32) -> (autogui::Rect, u32) {
        // SAFETY: plain queries; `info` and the DPI outputs outlive the calls.
        unsafe {
            let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            let bounds = if !monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0 {
                let r = info.rcMonitor;
                autogui::Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
            } else {
                autogui::Rect::new(
                    0,
                    0,
                    GetSystemMetrics(SM_CXSCREEN),
                    GetSystemMetrics(SM_CYSCREEN),
                )
            };
            let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
            if monitor.is_null()
                || GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) < 0
            {
                dpi_x = 96;
            }
            (bounds, dpi_x.max(96))
        }
    }

    fn hide_marker(hwnd: HWND) {
        *lock(&SHOWN) = None;
        // SAFETY: the window belongs to this thread.
        unsafe {
            KillTimer(hwnd, MARKER_TIMER);
            ShowWindow(hwnd, SW_HIDE);
        }
    }

    /// Takes the pending marker, sizes the window around it and shows it.
    fn show_marker(hwnd: HWND) {
        let Some(shared) = SHARED.get() else {
            return;
        };
        let Some((marker, deadline)) = lock(&shared.pending).take() else {
            return;
        };
        if Instant::now() >= deadline || autogui::stop::chord_down() {
            hide_marker(hwnd);
            return;
        }
        let (monitor, dpi) = monitor_at(marker.at.x, marker.at.y);
        let label = wide(&marker.label);
        let font = label_font(dpi);
        let text = extent(hwnd, font, &label);
        // SAFETY: the font was created above and is no longer selected.
        unsafe { DeleteObject(font as _) };
        let layout = marker::layout(&marker, dpi, text, monitor);
        let window = layout.window;
        *lock(&SHOWN) = Some(Shown {
            layout,
            label,
            dpi,
            deadline,
        });
        // SAFETY: the window belongs to this thread; it never activates.
        unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                window.left,
                window.top,
                window.width,
                window.height,
                SWP_NOACTIVATE,
            );
            InvalidateRect(hwnd, std::ptr::null(), 1);
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            UpdateWindow(hwnd);
            SetTimer(hwnd, MARKER_TIMER, MARKER_TICK_MS, None);
        }
    }

    fn paint_marker(hwnd: HWND) {
        let shown = lock(&SHOWN);
        // SAFETY: standard WM_PAINT handling on this thread's window;
        // every GDI object created here is deselected and deleted before
        // returning, and every pointer passed lives for its call.
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut client = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            GetClientRect(hwnd, &mut client);
            let key = CreateSolidBrush(KEY);
            FillRect(dc, &client, key);
            DeleteObject(key as _);
            if let Some(shown) = shown.as_ref() {
                let l = &shown.layout;
                let points: Vec<POINT> = l.path.iter().map(|&(x, y)| POINT { x, y }).collect();
                // Keep the wider white outline inside the ring's box.
                let inset = (l.pen + 2) / 2 + 1;
                let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
                // White outline first, red on top: visible on any background.
                for (color, width) in [(WHITE, l.pen + 2), (RED, l.pen)] {
                    let pen = CreatePen(PS_SOLID, width, color);
                    let old_pen = SelectObject(dc, pen as _);
                    if let Some(r) = l.rect {
                        Rectangle(dc, r.left, r.top, r.right(), r.bottom());
                    }
                    if points.len() >= 2 {
                        Polyline(dc, points.as_ptr(), points.len() as i32);
                    }
                    Ellipse(
                        dc,
                        l.ring.left + inset,
                        l.ring.top + inset,
                        l.ring.right() - inset,
                        l.ring.bottom() - inset,
                    );
                    SelectObject(dc, old_pen);
                    DeleteObject(pen as _);
                }
                // Label pill: red fill, thin white edge, white text.
                let fill = CreateSolidBrush(RED);
                let edge = CreatePen(PS_SOLID, 1, WHITE);
                SelectObject(dc, fill as _);
                let old_pen = SelectObject(dc, edge as _);
                let b = l.label;
                RoundRect(dc, b.left, b.top, b.right(), b.bottom(), b.height, b.height);
                SelectObject(dc, old_pen);
                SelectObject(dc, old_brush);
                DeleteObject(edge as _);
                DeleteObject(fill as _);
                let font = label_font(shown.dpi);
                let old_font = SelectObject(dc, font as _);
                SetBkMode(dc, TRANSPARENT as _);
                SetTextColor(dc, WHITE);
                let mut text = shown.label.clone();
                let mut rect = RECT {
                    left: b.left,
                    top: b.top,
                    right: b.right(),
                    bottom: b.bottom(),
                };
                DrawTextW(
                    dc,
                    text.as_mut_ptr(),
                    -1,
                    &mut rect,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                SelectObject(dc, old_font);
                DeleteObject(font as _);
            }
            EndPaint(hwnd, &ps);
        }
    }

    unsafe extern "system" fn marker_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_NCHITTEST => HTTRANSPARENT as LRESULT,
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            // The window is re-placed in physical pixels on every marker.
            WM_DPICHANGED => 0,
            WM_PAINT => {
                paint_marker(hwnd);
                0
            }
            MARK => {
                show_marker(hwnd);
                0
            }
            HIDE => {
                hide_marker(hwnd);
                0
            }
            WM_TIMER => {
                let expired = lock(&SHOWN)
                    .as_ref()
                    .is_none_or(|shown| Instant::now() >= shown.deadline);
                // The stop latch trips on its own thread; hide at once.
                let stop = autogui::stop::chord_down();
                if stop && let Some(shared) = SHARED.get() {
                    lock(&shared.pending).take();
                }
                if expired || stop {
                    hide_marker(hwnd);
                }
                0
            }
            // SAFETY: default handling for every other message.
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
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
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE,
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

    /// The "Computer use! Don't move!" notice window.
    fn create_notice(instance: HINSTANCE) -> Option<HWND> {
        let hwnd = create(instance, "AutoGuiComputerUseNotice", Some(proc))?;
        // SAFETY: the window belongs to this thread.
        unsafe { SetLayeredWindowAttributes(hwnd, 0, ALPHA, LWA_ALPHA) };
        let hwnd = exclude_from_capture(hwnd)?;
        // SAFETY: GDI and window calls on this thread's window; every pointer
        // passed lives for the duration of its call.
        unsafe {
            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
            let head_font = font(20 * dpi / 96, 700);
            let sub_font = font(13 * dpi / 96, 400);
            HEAD_FONT.store(head_font as isize, Ordering::Relaxed);
            SUB_FONT.store(sub_font as isize, Ordering::Relaxed);
            let head = wide(HEADLINE);
            let sub = wide(subline());
            let (head_w, head_h) = extent(hwnd, head_font, &head);
            let (sub_w, sub_h) = extent(hwnd, sub_font, &sub);
            HEAD_HEIGHT.store(head_h, Ordering::Relaxed);
            let pad = 8 * dpi / 96;
            let width = head_w.max(sub_w) + 4 * pad;
            let height = head_h + sub_h + 2 * pad + 2 * dpi / 96;
            let x = (GetSystemMetrics(SM_CXSCREEN) - width) / 2;
            let y = 12 * dpi / 96;
            SetWindowPos(hwnd, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE);
            let radius = 14 * dpi / 96;
            SetWindowRgn(
                hwnd,
                CreateRoundRectRgn(0, 0, width + 1, height + 1, radius, radius),
                1,
            );
            SetTimer(hwnd, 1, TICK_MS, None);
        }
        if let Some(shared) = SHARED.get() {
            shared.hwnd.store(hwnd as isize, Ordering::Release);
            if recent(shared) {
                show(hwnd);
            }
        }
        Some(hwnd)
    }

    /// The action marker window; shows a marker requested before it existed.
    fn create_marker(instance: HINSTANCE) -> Option<HWND> {
        let hwnd = create(instance, "AutoGuiActionMarker", Some(marker_proc))?;
        // SAFETY: the window belongs to this thread.
        let layered = unsafe {
            SetLayeredWindowAttributes(hwnd, KEY, MARKER_ALPHA, LWA_COLORKEY | LWA_ALPHA)
        };
        if layered == 0 {
            // SAFETY: the window belongs to this thread.
            unsafe { DestroyWindow(hwnd) };
            return None;
        }
        let hwnd = exclude_from_capture(hwnd)?;
        if let Some(shared) = SHARED.get() {
            shared.marker_hwnd.store(hwnd as isize, Ordering::SeqCst);
            if lock(&shared.pending).is_some() {
                send(hwnd as isize, MARK);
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notice_text_and_timing() {
        assert_eq!(HEADLINE, "Computer use! Don't move!");
        assert!(subline().contains("Ctrl+Alt+F12"));
        assert!(IDLE >= Duration::from_secs(5));
    }

    #[test]
    fn unknown_windows_are_not_the_overlay() {
        assert!(!is_overlay(0));
        assert!(!is_overlay(0x1234));
    }

    #[test]
    fn mark_and_hide_are_safe_without_a_window() {
        use crate::marker::{Marker, TTL};
        // Unit tests never touch() (the overlay setting is off), so there is
        // no overlay thread: both calls must be quiet no-ops.
        mark(Marker::at(autogui::Point::new(10, 10), "click"), TTL);
        mark(Marker::at(autogui::Point::new(-10, -10), ""), Duration::MAX);
        hide();
        hide();
        assert!(!is_overlay(0));
    }

    /// The marker never shows up in a capture of the pixels under it.
    #[cfg(all(windows, feature = "os"))]
    #[test]
    #[ignore = "shows the on-screen notice and marker; requires AUTOGUI_LIVE=1"]
    fn marker_is_excluded_from_capture() {
        use crate::marker::{Marker, TTL};
        use autogui::{AutoGui, Point, Rect};
        assert_eq!(std::env::var("AUTOGUI_LIVE").ok().as_deref(), Some("1"));
        let mut gui = AutoGui::new().expect("backend");
        let size = gui.size().expect("screen size");
        let centre = Point::new(size.width / 2, size.height / 2);
        let region = Rect::new(centre.x - 32, centre.y - 32, 64, 64);
        touch();
        // Let the overlay thread create its windows.
        std::thread::sleep(Duration::from_millis(300));
        let before = gui.screenshot_region(region).expect("capture");
        mark(Marker::at(centre, "click").with_rect(region), TTL);
        std::thread::sleep(Duration::from_millis(150));
        let during = gui.screenshot_region(region).expect("capture");
        hide();
        assert_eq!(before, during, "the marker must not appear in captures");
    }
}
