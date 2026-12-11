use super::{
    HIDE, MARK, SHARED, create, exclude_from_capture, extent, font, lock, rgb, send, wide,
};
use crate::marker::{self, Layout};
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::Instant;
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreatePen, CreateSolidBrush, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    DeleteObject, DrawTextW, Ellipse, EndPaint, FillRect, GetMonitorInfoW, GetStockObject,
    InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, NULL_BRUSH,
    PAINTSTRUCT, PS_SOLID, Polyline, Rectangle, RoundRect, SelectObject, SetBkMode, SetTextColor,
    TRANSPARENT, UpdateWindow,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetClientRect, GetSystemMetrics, HTTRANSPARENT, HWND_TOPMOST,
    KillTimer, LWA_ALPHA, LWA_COLORKEY, MA_NOACTIVATE, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetLayeredWindowAttributes, SetTimer, SetWindowPos,
    ShowWindow, WM_DPICHANGED, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_PAINT, WM_TIMER,
};

// Action marker: magenta is the transparent colour key, so only the
// ring, path, frame and label are drawn; the rest is see-through.
const MARKER_TIMER: usize = 2;
const MARKER_TICK_MS: u32 = 50;
const MARKER_ALPHA: u8 = 230;
const KEY: u32 = rgb(255, 0, 255);
const RED: u32 = rgb(239, 68, 68);
const WHITE: u32 = rgb(255, 255, 255);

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

/// The action marker window; shows a marker requested before it existed.
pub(super) fn create_marker(instance: HINSTANCE) -> Option<HWND> {
    let hwnd = create(instance, "AutoGuiActionMarker", Some(marker_proc))?;
    // SAFETY: the window belongs to this thread.
    let layered =
        unsafe { SetLayeredWindowAttributes(hwnd, KEY, MARKER_ALPHA, LWA_COLORKEY | LWA_ALPHA) };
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
