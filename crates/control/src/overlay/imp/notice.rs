use super::{HIDE, SHARED, SHOW, create, exclude_from_capture, extent, font, recent, rgb, wide};
use crate::overlay::{HEADLINE, subline};
use std::ffi::c_void;
use std::sync::atomic::{AtomicI32, AtomicIsize, Ordering};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateRoundRectRgn, CreateSolidBrush, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE,
    DT_TOP, DeleteObject, DrawTextW, EndPaint, FillRect, FrameRgn, PAINTSTRUCT, SelectObject,
    SetBkMode, SetTextColor, SetWindowRgn, TRANSPARENT,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetClientRect, GetSystemMetrics, HTTRANSPARENT, HWND_TOPMOST, IsWindowVisible,
    LWA_ALPHA, MA_NOACTIVATE, SM_CXSCREEN, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SetLayeredWindowAttributes, SetTimer, SetWindowPos, ShowWindow, WM_MOUSEACTIVATE,
    WM_NCHITTEST, WM_PAINT, WM_TIMER,
};

const TICK_MS: u32 = 250;
// About 44% opaque: half of the first 88%, so the desktop stays visible.
const ALPHA: u8 = 112;
// Calm "assistant at work" blue: an alarm palette (black/orange/yellow)
// made people think the computer had failed.
const BACKGROUND: u32 = rgb(37, 99, 235);
const BORDER: u32 = rgb(147, 197, 253);
const HEADLINE_COLOR: u32 = rgb(255, 255, 255);
const SUBLINE_COLOR: u32 = rgb(219, 234, 254);

// GDI fonts and the headline height, set once by the overlay thread.
static HEAD_FONT: AtomicIsize = AtomicIsize::new(0);
static SUB_FONT: AtomicIsize = AtomicIsize::new(0);
static HEAD_HEIGHT: AtomicI32 = AtomicI32::new(0);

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
        let edge = CreateRoundRectRgn(0, 0, client.right + 1, client.bottom + 1, radius, radius);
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

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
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

/// The "Computer use! Don't move!" notice window.
pub(super) fn create_notice(instance: HINSTANCE) -> Option<HWND> {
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
