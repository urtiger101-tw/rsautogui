//! End-to-end check of `capture {marks:true}` (Set-of-Mark) and JPEG output
//! against a fixture window this test creates. Input goes only to that
//! fixture. Run with `AUTOGUI_LIVE=1` and `AUTOGUI_MCP_EXE` pointing at a
//! built `autogui-control.exe`.
#![cfg(all(windows, feature = "os", feature = "agent"))]

#[path = "support/mcp_client.rs"]
#[allow(dead_code)]
mod mcp_client;

use autogui::{AutoGui, Point, Rect};
use base64::Engine;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{COLOR_WINDOW, DEFAULT_GUI_FONT, GetStockObject, UpdateWindow},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
        WindowsAndMessaging::*,
    },
};

static ALPHA_CLICKS: AtomicUsize = AtomicUsize::new(0);
static BETA_CLICKS: AtomicUsize = AtomicUsize::new(0);
const ALPHA_ID: usize = 200;
const BETA_ID: usize = 201;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_COMMAND if (wparam >> 16) & 0xffff == 0 => {
            match wparam & 0xffff {
                ALPHA_ID => ALPHA_CLICKS.fetch_add(1, Ordering::SeqCst),
                BETA_ID => BETA_CLICKS.fetch_add(1, Ordering::SeqCst),
                _ => 0,
            };
            return 0;
        }
        WM_CLOSE => {
            // SAFETY: `hwnd` is the window being dispatched on its own thread.
            unsafe { DestroyWindow(hwnd) };
            return 0;
        }
        WM_DESTROY => {
            // SAFETY: posts to this window thread's own queue.
            unsafe { PostQuitMessage(0) };
            return 0;
        }
        _ => {}
    }
    // SAFETY: forwards the exact arguments this procedure received.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

struct Fixture {
    window: isize,
    alpha: isize,
    beta: isize,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Fixture {
    fn open(title: &str) -> Self {
        let title = title.to_owned();
        let (sender, receiver) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || {
            // SAFETY: a documented DPI context constant; affects only this thread.
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
            let class_name = wide(&title);
            // SAFETY: a null module name returns this executable's handle.
            let module = unsafe { GetModuleHandleW(std::ptr::null()) };
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: module,
                lpszClassName: class_name.as_ptr(),
                hbrBackground: (COLOR_WINDOW + 1) as _,
                // SAFETY: loads the standard arrow cursor.
                hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
                ..Default::default()
            };
            // SAFETY: `class` is initialised and its strings outlive the call.
            assert_ne!(unsafe { RegisterClassW(&class) }, 0);
            // SAFETY: window creation on the thread that pumps its messages;
            // all wide strings are NUL-terminated and alive for the call.
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    class_name.as_ptr(),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                    240,
                    200,
                    560,
                    320,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    module,
                    std::ptr::null(),
                )
            };
            assert!(!hwnd.is_null());
            let button = |label: &str, x: i32, id: usize| {
                // SAFETY: child BUTTON of the live parent created above.
                let child = unsafe {
                    CreateWindowExW(
                        0,
                        wide("BUTTON").as_ptr(),
                        wide(label).as_ptr(),
                        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
                        x,
                        80,
                        180,
                        60,
                        hwnd,
                        id as _,
                        module,
                        std::ptr::null(),
                    )
                };
                assert!(!child.is_null());
                // SAFETY: stock font handle sent to a live child window.
                unsafe {
                    SendMessageW(
                        child,
                        WM_SETFONT,
                        GetStockObject(DEFAULT_GUI_FONT) as usize,
                        1,
                    );
                    UpdateWindow(child);
                }
                child as isize
            };
            let alpha = button("Mark Alpha", 40, ALPHA_ID);
            let beta = button("Mark Beta", 280, BETA_ID);
            // SAFETY: `hwnd` is the live window created on this thread.
            unsafe { UpdateWindow(hwnd) };
            sender.send((hwnd as isize, alpha, beta)).unwrap();
            let mut message = MSG::default();
            // SAFETY: standard message loop on the creating thread.
            while unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) } > 0 {
                // SAFETY: `message` was filled by GetMessageW on this thread.
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            // SAFETY: the class registered above, after its window is gone.
            unsafe { UnregisterClassW(class_name.as_ptr(), module) };
        });
        let (window, alpha, beta) = receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("create marks fixture");
        Self {
            window,
            alpha,
            beta,
            thread: Some(thread),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // SAFETY: IsWindow validates the handle; WM_CLOSE carries no pointers.
        unsafe {
            if IsWindow(self.window as HWND) != 0 {
                PostMessageW(self.window as HWND, WM_CLOSE, 0, 0);
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn native_rect(hwnd: isize) -> Rect {
    // SAFETY: affects only this thread; restored below.
    let old = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let mut rect = RECT::default();
    // SAFETY: `rect` is a writable RECT that outlives the call.
    let ok = unsafe { GetWindowRect(hwnd as HWND, &mut rect) };
    // SAFETY: restores the context returned above on the same thread.
    unsafe { SetThreadDpiAwarenessContext(old) };
    assert_ne!(ok, 0);
    Rect::new(
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
    )
}

fn wait_until(condition: impl Fn() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "fixture did not receive the click"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn contains(rect: Rect, point: Point) -> bool {
    point.x >= rect.left
        && point.y >= rect.top
        && point.x < rect.left + rect.width
        && point.y < rect.top + rect.height
}

/// Parses the JSON block and decodes the image block of a capture result.
fn split(result: &Value) -> (Value, String, Vec<u8>) {
    assert_eq!(result["isError"], false, "{result}");
    let metadata: Value =
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    let mime = result["content"][1]["mimeType"]
        .as_str()
        .unwrap()
        .to_owned();
    let data = base64::engine::general_purpose::STANDARD
        .decode(result["content"][1]["data"].as_str().unwrap())
        .unwrap();
    (metadata, mime, data)
}

fn mark<'a>(metadata: &'a Value, name: &str) -> &'a Value {
    metadata["marks"]
        .as_array()
        .expect("marks array")
        .iter()
        .find(|m| m["name"] == name)
        .unwrap_or_else(|| panic!("no mark named {name}: {}", metadata["marks"]))
}

fn json_rect(value: &Value) -> Rect {
    let n = |k: &str| value[k].as_i64().unwrap() as i32;
    Rect::new(n("left"), n("top"), n("width"), n("height"))
}

#[test]
#[ignore = "creates its own Windows fixture and clicks only inside it; requires AUTOGUI_LIVE=1 and AUTOGUI_MCP_EXE"]
fn capture_marks_end_to_end() {
    assert_eq!(std::env::var("AUTOGUI_LIVE").ok().as_deref(), Some("1"));
    let executable = std::env::var("AUTOGUI_MCP_EXE").expect("AUTOGUI_MCP_EXE");
    let mut gui = AutoGui::new().expect("desktop backend");
    let pointer = gui.position().unwrap();
    assert!(
        !gui.settings().failsafe_points.contains(&pointer),
        "cursor is at the fail-safe corner"
    );
    let title = format!("AutoGui marks fixture {}", std::process::id());
    let fixture = Fixture::open(&title);
    std::thread::sleep(Duration::from_millis(300));
    let alpha_rect = native_rect(fixture.alpha);
    let beta_rect = native_rect(fixture.beta);

    let mut client = mcp_client::Client::start(&executable);
    let list = client.tool("windows_list", json!({"title":title}));
    assert_eq!(list["windows"].as_array().unwrap().len(), 1);
    let target = list["windows"][0]["target"].as_str().unwrap().to_owned();

    // 1. Marked JPEG capture.
    let started = Instant::now();
    let jpeg = client.raw_tool(
        "capture",
        json!({"target":target,"marks":true,"format":"jpeg","quality":75}),
    );
    let jpeg_ms = started.elapsed().as_millis();
    let (metadata, mime, data) = split(&jpeg);
    assert_eq!(mime, "image/jpeg");
    assert_eq!(metadata["format"], "jpeg");
    let decoded = image::load_from_memory(&data).expect("valid JPEG");
    assert_eq!(
        (u64::from(decoded.width()), u64::from(decoded.height())),
        (
            metadata["image"]["width"].as_u64().unwrap(),
            metadata["image"]["height"].as_u64().unwrap()
        )
    );
    if let Ok(out) = std::env::var("AUTOGUI_MARKS_OUT") {
        std::fs::write(&out, &data).expect("write annotated JPEG");
    }
    let region = json_rect(&metadata["region"]);
    let scale = metadata["scale"].as_f64().unwrap();
    let marks = metadata["marks"].as_array().unwrap();
    assert!(!marks.is_empty() && marks.len() <= 255);
    assert_eq!(metadata["marks_truncated"], false);
    for (i, m) in marks.iter().enumerate() {
        assert_eq!(m["mark"].as_u64().unwrap(), i as u64 + 1, "numbered 1..N");
    }
    for (name, native) in [("Mark Alpha", alpha_rect), ("Mark Beta", beta_rect)] {
        let m = mark(&metadata, name);
        assert_eq!(json_rect(&m["rect"]), native, "{name} rect");
        let desktop = Point::new(
            region.left + (m["x"].as_f64().unwrap() / scale).round() as i32,
            region.top + (m["y"].as_f64().unwrap() / scale).round() as i32,
        );
        assert!(
            contains(native, desktop),
            "{name} centre {desktop:?} in {native:?}"
        );
    }
    println!(
        "PASS capture marks+jpeg: {} marks, {}x{} JPEG {} bytes, {} ms",
        marks.len(),
        decoded.width(),
        decoded.height(),
        data.len(),
        jpeg_ms
    );

    // 2. ui_click by the mark's element ref.
    let element = mark(&metadata, "Mark Alpha")["element"]
        .as_str()
        .unwrap()
        .to_owned();
    let clicked = client.tool("ui_click", json!({"target":target,"element":element}));
    wait_until(|| ALPHA_CLICKS.load(Ordering::SeqCst) == 1);
    println!(
        "PASS ui_click by mark element {element}: method {}",
        clicked["method"]
    );

    // 3. click_at the mark's image point, with a marked PNG capture as proof.
    let beta_centre = autogui::center(beta_rect);
    // Hover first so the proof's baseline includes the button hover state.
    gui.move_to_xy(beta_centre.x, beta_centre.y).unwrap();
    std::thread::sleep(Duration::from_millis(250));
    let started = Instant::now();
    let png = client.raw_tool("capture", json!({"target":target,"marks":true}));
    let png_ms = started.elapsed().as_millis();
    let (metadata, mime, png_data) = split(&png);
    assert_eq!(mime, "image/png");
    let beta = mark(&metadata, "Mark Beta");
    client.tool(
        "click_at",
        json!({"target":target,"capture_id":metadata["capture_id"],"x":beta["x"],"y":beta["y"]}),
    );
    wait_until(|| BETA_CLICKS.load(Ordering::SeqCst) == 1);
    assert_eq!(ALPHA_CLICKS.load(Ordering::SeqCst), 1);
    println!(
        "PASS click_at mark point ({}, {}): PNG {} bytes, {} ms; JPEG is {:.0}% of PNG",
        beta["x"],
        beta["y"],
        png_data.len(),
        png_ms,
        100.0 * data.len() as f64 / png_data.len() as f64
    );

    // Old refs are replaced by the newer marked capture.
    let stale = client.raw_tool("ui_click", json!({"target":target,"element":element}));
    assert_eq!(
        stale["isError"], true,
        "refs from an older capture are stale"
    );
    assert_eq!(ALPHA_CLICKS.load(Ordering::SeqCst), 1);
    println!("PASS stale element ref rejected after a newer marked capture");

    drop(client);
    if gui.position().is_ok() {
        let _ = gui.move_to_xy(pointer.x, pointer.y);
    }
}
