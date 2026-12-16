#![cfg(all(windows, feature = "os", feature = "opencv"))]
#![allow(
    clippy::disallowed_methods,
    reason = "asserts that drags release the mouse button"
)]

use autogui::{AutoGui, Error, LocateOptions, Point, Rect};
#[cfg(feature = "agent")]
#[path = "support/mcp_client.rs"]
mod mcp_client;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{COLOR_WINDOW, DEFAULT_GUI_FONT, GetStockObject, UpdateWindow},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::EM_SETSEL,
        HiDpi::{
            AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT,
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, DPI_AWARENESS_CONTEXT_UNAWARE,
            GetThreadDpiAwarenessContext, SetThreadDpiAwarenessContext,
        },
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON},
        WindowsAndMessaging::*,
    },
};

static SCROLL_EVENTS: AtomicUsize = AtomicUsize::new(0);
static EDIT_CHAR_EVENTS: AtomicUsize = AtomicUsize::new(0);
static DOUBLE_CLICKS: AtomicUsize = AtomicUsize::new(0);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

struct DpiScope(DPI_AWARENESS_CONTEXT);
impl DpiScope {
    fn set(context: DPI_AWARENESS_CONTEXT) -> Self {
        // SAFETY: Test fixture: the call takes a documented DPI context constant and only affects the calling thread. The previous
        // context is checked to be non-null and restored on drop.
        let old = unsafe { SetThreadDpiAwarenessContext(context) };
        assert!(!old.is_null());
        Self(old)
    }
}
impl Drop for DpiScope {
    fn drop(&mut self) {
        // SAFETY: `self.0` is the context returned by SetThreadDpiAwarenessContext on this same thread (the guard is dropped
        // where it was created), so restoring it is valid.
        unsafe {
            SetThreadDpiAwarenessContext(self.0);
        }
    }
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            SCROLL_EVENTS.fetch_add(1, Ordering::SeqCst);
            return 0;
        }
        WM_NCCREATE => {
            // SAFETY: For WM_NCCREATE, `lparam` is documented to point to a valid CREATESTRUCTW that lives for the duration of the
            // message dispatch, so the reference does not outlive it.
            let create = unsafe { &*(lparam as *const CREATESTRUCTW) };
            // SAFETY: `hwnd` is the window currently receiving WM_NCCREATE on its own thread; `lpCreateParams` is the counter pointer
            // supplied to CreateWindowExW, stored as an opaque integer.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
            }
        }
        WM_COMMAND if wparam & 0xffff == 100 && (wparam >> 16) & 0xffff == 0 => {
            // SAFETY: `hwnd` is the window being dispatched on its thread; the GWLP_USERDATA slot holds the counter pointer stored in
            // WM_NCCREATE (or null, which is checked just below).
            let counter = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const AtomicUsize;
            if !counter.is_null() {
                // SAFETY: `counter` is non-null (checked above) and points to the AtomicUsize inside the fixture's Arc, which is kept
                // alive until after the window is destroyed; only a shared reference is formed and AtomicUsize is Sync.
                unsafe { &*counter }.fetch_add(1, Ordering::SeqCst);
            }
            return 0;
        }
        WM_CLOSE => {
            // SAFETY: `hwnd` is the window being dispatched on its own thread, so destroying it from its window procedure is valid.
            unsafe {
                DestroyWindow(hwnd);
            }
            return 0;
        }
        WM_COMMAND if wparam & 0xffff == 102 => {
            // The fixture owns this application shortcut; bare classic EDIT
            // controls do not supply Ctrl+A without application support.
            // SAFETY: `hwnd` is the window being dispatched; GetDlgItem returns the edit control child (or null, which
            // SendMessageW tolerates), and EM_SETSEL takes plain integer arguments with no pointers.
            unsafe {
                SendMessageW(GetDlgItem(hwnd, 101), EM_SETSEL, 0, -1);
            }
            return 0;
        }
        WM_DESTROY => {
            // SAFETY: PostQuitMessage takes only an exit code and posts to the current thread's queue, which is this window thread's.
            unsafe {
                PostQuitMessage(0);
            }
            return 0;
        }
        _ => {}
    }
    // SAFETY: Forwarding the exact arguments received by this window procedure to the default procedure is the documented
    // contract for unhandled messages.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

#[derive(Clone, Copy)]
struct Handles {
    window: isize,
    button: isize,
    edit: isize,
}

struct Fixture {
    handles: Handles,
    clicks: Arc<AtomicUsize>,
    thread: Option<std::thread::JoinHandle<()>>,
    previous_foreground: isize,
    previous_pointer: Point,
}

impl Fixture {
    fn open(title: &str, previous_pointer: Point) -> Self {
        // SAFETY: GetForegroundWindow takes no arguments and returns a handle value that is only stored as an integer.
        let previous_foreground = unsafe { GetForegroundWindow() } as isize;
        let title = title.to_string();
        let clicks = Arc::new(AtomicUsize::new(0));
        let callback_clicks = Arc::clone(&clicks);
        let (sender, receiver) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || {
            let _dpi = DpiScope::set(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let class_name = wide(&title);
            // SAFETY: A null module name asks for the current executable's module handle; no pointer is dereferenced.
            let module = unsafe { GetModuleHandleW(std::ptr::null()) };
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: module,
                lpszClassName: class_name.as_ptr(),
                hbrBackground: (COLOR_WINDOW + 1) as _,
                // SAFETY: A null instance with the predefined IDC_ARROW resource id is the documented way to load the standard cursor.
                hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
                ..Default::default()
            };
            // SAFETY: `class` is a fully initialised WNDCLASSW; `class_name` is a NUL-terminated UTF-16 buffer that outlives the call
            // and `procedure` is a valid `extern "system"` window procedure.
            assert_ne!(unsafe { RegisterClassW(&class) }, 0);
            // SAFETY: Window creation runs on this dedicated window thread that also pumps its messages; `class_name` and the
            // other wide strings are NUL-terminated buffers alive for the call, and the class was registered just above.
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    class_name.as_ptr(),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                    220,
                    180,
                    520,
                    340,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    module,
                    Arc::as_ptr(&callback_clicks) as *const _,
                )
            };
            assert!(!hwnd.is_null());
            // SAFETY: Child BUTTON creation with `hwnd` as the live parent created above on this thread; the class and title buffers
            // are NUL-terminated and outlive the call.
            let button = unsafe {
                CreateWindowExW(
                    0,
                    wide("BUTTON").as_ptr(),
                    wide("辨識測試按鈕 7X").as_ptr(),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
                    40,
                    60,
                    190,
                    60,
                    hwnd,
                    100usize as _,
                    module,
                    std::ptr::null(),
                )
            };
            // SAFETY: Child EDIT creation with `hwnd` as the live parent created above on this thread; the class and title buffers
            // are NUL-terminated and outlive the call.
            let edit = unsafe {
                CreateWindowExW(
                    WS_EX_CLIENTEDGE,
                    wide("EDIT").as_ptr(),
                    wide("").as_ptr(),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32,
                    40,
                    155,
                    350,
                    40,
                    hwnd,
                    101usize as _,
                    module,
                    std::ptr::null(),
                )
            };
            assert!(!button.is_null() && !edit.is_null());
            // Win32 probes this buffer with DWORD alignment although ACCEL's
            // packed Rust ABI only guarantees two-byte alignment.
            #[repr(align(4))]
            struct AlignedAccelerator(ACCEL);
            let shortcut = AlignedAccelerator(ACCEL {
                fVirt: FVIRTKEY | FCONTROL,
                key: u16::from(b'A'),
                cmd: 102,
            });
            // SAFETY: `shortcut.0` is an initialised ACCEL and the count of 1 matches the single entry passed; the table is
            // destroyed after the message loop.
            let accelerator = unsafe { CreateAcceleratorTableW(&shortcut.0, 1) };
            assert!(
                !accelerator.is_null(),
                "CreateAcceleratorTableW: {}",
                std::io::Error::last_os_error()
            );
            for control in [button, edit] {
                // SAFETY: `control` is a live child window created above on this thread; WM_SETFONT passes a stock font handle and
                // a redraw flag, with no borrowed pointers.
                unsafe {
                    SendMessageW(
                        control,
                        WM_SETFONT,
                        GetStockObject(DEFAULT_GUI_FONT) as usize,
                        1,
                    );
                    UpdateWindow(control);
                }
            }
            // SAFETY: `hwnd` is the live window created on this thread.
            unsafe {
                UpdateWindow(hwnd);
            }
            sender
                .send(Handles {
                    window: hwnd as isize,
                    button: button as isize,
                    edit: edit as isize,
                })
                .unwrap();
            let mut message = MSG::default();
            let mut drift = false;
            // SAFETY: `message` is a valid MSG on the stack, a null window handle retrieves messages for this thread, and the loop
            // runs on the thread that created the windows.
            while unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) } > 0 {
                if message.hwnd == hwnd && message.message == WM_APP {
                    drift = true;
                    continue;
                }
                if message.message == WM_CHAR && message.hwnd == edit {
                    EDIT_CHAR_EVENTS.fetch_add(1, Ordering::SeqCst);
                }
                if message.message == WM_LBUTTONDBLCLK && message.hwnd == button {
                    DOUBLE_CLICKS.fetch_add(1, Ordering::SeqCst);
                }
                // SAFETY: `accelerator` is the live table created above, `hwnd` the live window, and `message` a valid MSG; all are used
                // on the creating thread.
                if unsafe { TranslateAcceleratorW(hwnd, accelerator, &message) } != 0 {
                    continue;
                }
                // SAFETY: `message` was filled by GetMessageW and is a valid MSG used on the thread that owns the message queue.
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                if drift && message.hwnd == button && message.message == WM_LBUTTONUP {
                    drift = false;
                    let center = autogui::center(native_rect(button as isize));
                    // SAFETY: move one pixel inside our button after the first release.
                    unsafe { SetCursorPos(center.x + 1, center.y) };
                }
            }
            // SAFETY: `accelerator` is the table created above, destroyed once after the loop ends; `class_name` is the same
            // NUL-terminated buffer used to register the class and `module` the module handle it was registered with.
            unsafe {
                DestroyAcceleratorTable(accelerator);
                UnregisterClassW(class_name.as_ptr(), module);
            }
        });
        let handles = receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("create native fixture");
        Self {
            handles,
            clicks,
            thread: Some(thread),
            previous_foreground,
            previous_pointer,
        }
    }

    fn restore_desktop(&self) {
        let _dpi = DpiScope::set(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // SAFETY: All calls use the fixture's live window handle (with a DPI-aware thread scope) and valid local POINT/RECT
        // out-parameters that outlive each call.
        unsafe {
            // Do not steal focus back if the user has switched to another app.
            if GetForegroundWindow() == self.handles.window as HWND {
                let mut point = windows_sys::Win32::Foundation::POINT::default();
                let width = GetSystemMetrics(SM_CXSCREEN);
                let height = GetSystemMetrics(SM_CYSCREEN);
                if GetCursorPos(&mut point) != 0
                    && !((point.x == 0 || point.x == width - 1)
                        && (point.y == 0 || point.y == height - 1))
                {
                    SetCursorPos(self.previous_pointer.x, self.previous_pointer.y);
                }
                if IsWindow(self.previous_foreground as HWND) != 0 {
                    SetForegroundWindow(self.previous_foreground as HWND);
                }
            }
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.restore_desktop();
        // SAFETY: IsWindow validates the handle first, so PostMessageW only targets a live window; WM_CLOSE carries no pointers.
        unsafe {
            if IsWindow(self.handles.window as HWND) != 0 {
                PostMessageW(self.handles.window as HWND, WM_CLOSE, 0, 0);
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn native_rect(hwnd: isize) -> Rect {
    let _dpi = DpiScope::set(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let mut rect = RECT::default();
    // SAFETY: `rect` is a valid, writable RECT on the stack that outlives the call; an invalid HWND merely fails the assert.
    assert_ne!(unsafe { GetWindowRect(hwnd as HWND, &mut rect) }, 0);
    Rect::new(
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
    )
}
fn native_text(hwnd: isize) -> String {
    // SAFETY: GetWindowTextLengthW takes only a window handle and returns a length; an invalid handle yields 0.
    let len = unsafe { GetWindowTextLengthW(hwnd as HWND) };
    let mut buffer = vec![0u16; len as usize + 1];
    // SAFETY: `buffer` holds `len + 1` u16 elements and its exact length is passed, so the write stays in bounds.
    let read = unsafe { GetWindowTextW(hwnd as HWND, buffer.as_mut_ptr(), buffer.len() as i32) };
    String::from_utf16_lossy(&buffer[..read as usize])
}
#[track_caller]
fn wait_until(mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "fixture did not receive expected operation"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
struct TempFile(std::path::PathBuf);
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(feature = "agent")]
fn capture_bounds(metadata: &serde_json::Value) -> Rect {
    let n = |key: &str| i32::try_from(metadata["region"][key].as_i64().unwrap()).unwrap();
    Rect::new(n("left"), n("top"), n("width"), n("height"))
}

#[cfg(all(feature = "agent", feature = "uia"))]
#[test]
#[ignore = "requires AUTOGUI_LIVE=1 and AUTOGUI_MCP_EXE, only edits a private fixture"]
fn verifies_fast_input_and_batch_proofs() {
    use serde_json::json;
    assert_eq!(std::env::var("AUTOGUI_LIVE").as_deref(), Ok("1"));
    let gui = AutoGui::new().unwrap();
    let title = format!("AutoGui throughput {}", std::process::id());
    let fixture = Fixture::open(&title, gui.position().unwrap());
    let window = gui.get_windows_with_title(&title).unwrap().remove(0);
    assert_eq!(window.hwnd(), fixture.handles.window);
    window.activate().unwrap();
    let mut client = mcp_client::Client::start(&std::env::var("AUTOGUI_MCP_EXE").unwrap());
    let list = client.tool("windows_list", json!({"title":title}));
    assert_eq!(list["windows"].as_array().unwrap().len(), 1);
    let target = &list["windows"][0]["target"];
    let edit = autogui::center(native_rect(fixture.handles.edit));
    let batch = client.tool(
        "run",
        json!({
            "steps":[{"tool":"capture","arguments":{"target":target,"marks":true,"max_width":320}}]
        }),
    );
    let meta = &batch["results"][0]["result"];
    assert!(meta["marks"].as_array().is_some_and(|m| !m.is_empty()));
    let id = &meta["capture_id"];
    let bounds = &meta["region"];
    let scale = meta["scale"].as_f64().unwrap();
    let x = ((i64::from(edit.x) - bounds["left"].as_i64().unwrap()) as f64 * scale).round() as i32;
    let y = ((i64::from(edit.y) - bounds["top"].as_i64().unwrap()) as f64 * scale).round() as i32;
    client.tool(
        "click_at",
        json!({"target":target,"capture_id":id,"x":x,"y":y}),
    );
    let snapshot = client.tool("ui_snapshot", json!({"target":target}));
    let field = snapshot["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["role"] == "Edit" && n["focused"] == true)
        .expect("fixture edit has focus");
    let text = "中🙂Rust123".repeat(125);
    let start = Instant::now();
    let result = client.tool(
        "ui_set_value",
        json!({"target":target,"element":field["element"],"text":text}),
    );
    assert_eq!(result["value_matches"], true);
    assert_eq!(native_text(fixture.handles.edit), text);
    eprintln!(
        "ValuePattern 1125 scalars verified in {:?}",
        start.elapsed()
    );
    for ms in [25, 5] {
        assert!(window.is_active().unwrap());
        client.tool("hotkey", json!({"target":target,"keys":["ctrl","a"]}));
        let sample = format!("{ms:02}{}", "中🙂Rust123".repeat(10));
        let start = Instant::now();
        client.tool(
            "type_text",
            json!({"target":target,"text":sample,"chunk_pause_ms":ms}),
        );
        let sent = start.elapsed();
        wait_until(|| native_text(fixture.handles.edit) == sample);
        eprintln!(
            "chunk_pause_ms={ms} sent {sent:?} verified {:?}",
            start.elapsed()
        );
    }
}

#[cfg(all(feature = "agent", feature = "uia"))]
#[test]
#[ignore = "requires AUTOGUI_LIVE=1 and AUTOGUI_MCP_EXE, clicks only a private fixture"]
fn guards_native_click_targets() {
    use serde_json::json;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
    assert_eq!(std::env::var("AUTOGUI_LIVE").as_deref(), Ok("1"));
    let executable = std::env::var("AUTOGUI_MCP_EXE").unwrap();
    let mut gui = AutoGui::new().unwrap();
    let title = format!("AutoGui click guard {}", std::process::id());
    let fixture = Fixture::open(&title, gui.position().unwrap());
    let window = gui.get_windows_with_title(&title).unwrap().remove(0);
    assert_eq!(window.hwnd(), fixture.handles.window);
    window.activate().unwrap();
    let button = fixture.handles.button;
    let point = autogui::center(native_rect(button));
    gui.move_to_xy(point.x, point.y).unwrap();
    let mut client = mcp_client::Client::start(&executable);
    let list = client.tool("windows_list", json!({"title":title}));
    assert_eq!(list["windows"].as_array().unwrap().len(), 1);
    let target = &list["windows"][0]["target"];
    let snapshot = client.tool("ui_snapshot", json!({"target":target}));
    let label = native_text(button);
    let button_ref = |snapshot: &serde_json::Value, label: &str| {
        snapshot["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["name"] == label)
            .unwrap()["element"]
            .clone()
    };
    let element = button_ref(&snapshot, &label);
    let click = json!({"target":target,"element":element,"action":"click"});
    // Warm up once before timing repeated lookups of a stationary button.
    let mut times = Vec::new();
    for i in 0..11 {
        let start = Instant::now();
        client.tool("ui_click", click.clone());
        if i > 0 {
            times.push(start.elapsed().as_micros());
        }
        wait_until(|| fixture.clicks.load(Ordering::SeqCst) == i + 1);
    }
    eprintln!("ui_click us: {times:?}");
    std::thread::sleep(Duration::from_millis(300));
    let shot = client.tool("capture", json!({"target":target}));
    let bounds = capture_bounds(&shot);
    let args = json!({"target":target,"capture_id":shot["capture_id"],
        "x":point.x-bounds.left,"y":point.y-bounds.top,"clicks":2});
    assert_ne!(
        // SAFETY: the fixture owns this live HWND. WM_APP carries no pointers.
        unsafe { PostMessageW(window.hwnd() as HWND, WM_APP, 0, 0) },
        0
    );
    let before = fixture.clicks.load(Ordering::SeqCst);
    let drift = client.raw_tool("click_at", args.clone());
    wait_until(|| fixture.clicks.load(Ordering::SeqCst) > before);
    let received = fixture.clicks.load(Ordering::SeqCst) - before;
    assert_eq!(gui.position().unwrap(), Point::new(point.x + 1, point.y));
    // SAFETY: a read-only query of the left button state.
    assert!(unsafe { GetAsyncKeyState(VK_LBUTTON as i32) } >= 0);
    assert_eq!(client.raw_tool("click_at", args)["isError"], true);

    // SAFETY: the fixture's button is live and the label outlives the call.
    unsafe { SetWindowTextW(button as HWND, wide("Different action").as_ptr()) };
    let stale = client.raw_tool("ui_click", click);
    eprintln!(
        "drift {:?}, received {received}, stale {:?}",
        drift["structuredContent"], stale["structuredContent"]
    );
    assert_eq!(received, 1);
    assert_eq!(drift["isError"], true);
    assert_eq!(drift["structuredContent"]["code"], "invalid_argument");
    assert_eq!(drift["structuredContent"]["retryable"], false);
    assert!(
        drift["structuredContent"]["message"]
            .as_str()
            .unwrap()
            .contains("1 of 2 clicks")
    );
    assert_eq!(stale["isError"], true);
    assert_eq!(stale["structuredContent"]["code"], "element_not_found");
    assert_eq!(fixture.clicks.load(Ordering::SeqCst), before + 1);

    let snapshot = client.tool("ui_snapshot", json!({"target":target}));
    let fresh = button_ref(&snapshot, "Different action");
    let click = json!({"target":target,"element":fresh,"action":"click"});
    let edit = fixture.handles.edit as HWND;
    // SAFETY: the live EDIT child belongs to this test. Put it over the
    // button within the same top-level window to exercise UIA hit testing.
    unsafe { SetWindowPos(edit, HWND_TOP, 40, 60, 190, 60, SWP_NOACTIVATE) };
    let covered = client.raw_tool("ui_click", click.clone());
    assert_eq!(covered["isError"], true, "{covered}");
    assert!(
        covered["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("another element"),
        "{covered}"
    );
    assert_eq!(fixture.clicks.load(Ordering::SeqCst), before + 1);
    // SAFETY: restore our live EDIT child to its original rectangle.
    unsafe { SetWindowPos(edit, HWND_TOP, 40, 155, 350, 40, SWP_NOACTIVATE) };
    client.tool("ui_click", click);
    wait_until(|| fixture.clicks.load(Ordering::SeqCst) == before + 2);

    // Wait outside the previous click's double-click interval. Assert that
    // Windows itself recognizes a good pair, not just that two sends succeeded.
    // SAFETY: GetDoubleClickTime takes no arguments.
    let gap = unsafe { GetDoubleClickTime() };
    std::thread::sleep(Duration::from_millis(u64::from(gap) + 100));
    let pairs = DOUBLE_CLICKS.load(Ordering::SeqCst);
    let shot = client.tool("capture", json!({"target":target}));
    client.tool(
        "click_at",
        json!({"target":target,"capture_id":shot["capture_id"],
        "x":point.x-bounds.left,"y":point.y-bounds.top,"clicks":2}),
    );
    wait_until(|| DOUBLE_CLICKS.load(Ordering::SeqCst) == pairs + 1);
}

#[test]
#[ignore = "creates its own Windows fixture, sends real input only to that fixture; requires AUTOGUI_LIVE=1"]
fn recognizes_and_controls_own_native_app() {
    assert_eq!(std::env::var("AUTOGUI_LIVE").ok().as_deref(), Some("1"));
    // Deliberately emulate a DPI-unaware embedding application.
    let _caller_dpi = DpiScope::set(DPI_AWARENESS_CONTEXT_UNAWARE);
    let mut gui = AutoGui::new().expect("connect desktop backend");
    gui.settings_mut().pause = Duration::from_millis(10);
    let pointer = gui.position().unwrap();
    assert!(
        !gui.settings().failsafe_points.contains(&pointer),
        "cursor is at the fail-safe corner"
    );
    let title = format!("AutoGui recognition fixture {}", std::process::id());
    let fixture = Fixture::open(&title, pointer);
    let windows = gui.get_windows_with_title(&title).unwrap();
    assert_eq!(windows.len(), 1);
    let window = &windows[0];
    assert_eq!(window.hwnd(), fixture.handles.window);
    window.resize_to(640, 480).unwrap();
    window.move_to(200, 150).unwrap();
    assert_eq!(
        window.box_rect().unwrap(),
        native_rect(fixture.handles.window)
    );
    assert_eq!(window.box_rect().unwrap(), Rect::new(200, 150, 640, 480));
    window.maximize().unwrap();
    window.minimize().unwrap();
    window
        .restore()
        .expect("unminimize previously maximized window without timeout");
    assert!(!window.is_minimized().unwrap() && window.is_maximized().unwrap());
    window.minimize().unwrap();
    window
        .move_to(200, 150)
        .expect("move normalizes minimized/maximized window");
    assert!(!window.is_minimized().unwrap() && !window.is_maximized().unwrap());
    window.maximize().unwrap();
    window.minimize().unwrap();
    window
        .resize_to(640, 480)
        .expect("resize normalizes minimized/maximized window");
    assert!(!window.is_minimized().unwrap() && !window.is_maximized().unwrap());
    window.move_to(200, 150).unwrap();
    window.minimize().unwrap();
    assert!(window.is_minimized().unwrap());
    window
        .activate()
        .expect("Windows must allow fixture activation before input");
    assert!(!window.is_minimized().unwrap() && window.is_active().unwrap());
    let edit = autogui::center(native_rect(fixture.handles.edit));
    gui.move_to_xy(edit.x, edit.y).unwrap();
    std::thread::sleep(Duration::from_millis(200));

    let button_rect = native_rect(fixture.handles.button);
    let mut template = gui.screenshot_region(button_rect).unwrap();
    assert_eq!(
        (template.width, template.height),
        (button_rect.width as u32, button_rect.height as u32)
    );
    assert!(
        template
            .pixels
            .as_chunks::<3>()
            .0
            .iter()
            .any(|p| p != &template.pixels[..3]),
        "fixture button must be visibly rendered"
    );
    let pixel = template.get_pixel(2, 2).unwrap();
    template
        .set_pixel(2, 2, autogui::Rgb::new(pixel.r ^ 1, pixel.g, pixel.b))
        .unwrap();
    let template_path =
        std::env::temp_dir().join(format!("autogui-fixture-{}.png", std::process::id()));
    let _temp = TempFile(template_path.clone());
    template.save(&template_path).unwrap();
    let options = LocateOptions {
        confidence: Some(0.98),
        region: Some(window.box_rect().unwrap()),
        min_search_time: Duration::from_secs(1),
        ..Default::default()
    };
    let found = gui
        .locate_screenshot_on_screen(&template, &options)
        .unwrap();
    assert_eq!(found, button_rect);
    assert!(window.is_active().unwrap());
    gui.click_image(&template_path, &options).unwrap();
    wait_until(|| fixture.clicks.load(Ordering::SeqCst) == 1);

    assert!(window.is_active().unwrap());
    gui.click_xy(edit.x, edit.y).unwrap();
    gui.write("Rust 畫面辨識測試 123", Duration::from_millis(5))
        .unwrap();
    wait_until(|| native_text(fixture.handles.edit) == "Rust 畫面辨識測試 123");
    {
        let mut held = gui.hold(&["ctrl"]).unwrap();
        held.press("a").unwrap();
    }
    gui.write("驗證完成", Duration::ZERO).unwrap();
    wait_until(|| native_text(fixture.handles.edit) == "驗證完成");
    println!(
        "PASS native workflow: physical coordinates, restore/activate, confidence recognition, click receipt, Unicode text and held modifier"
    );

    if let Ok(executable) = std::env::var("AUTOGUI_CONTROL_EXE") {
        let output = std::process::Command::new(&executable)
            .args(["type", &title, "+CLI"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        wait_until(|| native_text(fixture.handles.edit) == "驗證完成+CLI");
        let output = std::process::Command::new(&executable)
            .args([
                "click",
                &title,
                template_path.to_str().unwrap(),
                "0.95",
                "2",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        wait_until(|| fixture.clicks.load(Ordering::SeqCst) == 2);
        println!(
            "PASS app_control CLI: {}",
            String::from_utf8_lossy(&output.stdout).trim()
        );
    }

    #[cfg(feature = "agent")]
    let mut mcp_session = if let Ok(executable) = std::env::var("AUTOGUI_MCP_EXE") {
        use base64::Engine;
        use serde_json::json;
        let mut client = mcp_client::Client::start(&executable);
        let list = client.tool("windows_list", json!({"title":title}));
        assert_eq!(list["windows"].as_array().unwrap().len(), 1);
        let target = list["windows"][0]["target"].as_str().unwrap().to_owned();
        let stale = target;
        let list = client.tool("windows_list", json!({"title":title}));
        let target = list["windows"][0]["target"].as_str().unwrap().to_owned();
        assert_eq!(
            client.raw_tool("window_control", json!({"target":stale,"action":"inspect"}))["isError"],
            true
        );
        assert_eq!(
            client.raw_tool(
                "window_control",
                json!({"target":target,"action":"move","x":1})
            )["isError"],
            true
        );
        client.tool(
            "window_control",
            json!({"target":target,"action":"move","x":220,"y":170}),
        );
        assert_eq!(native_rect(fixture.handles.window).left, 220);
        client.tool(
            "window_control",
            json!({"target":target,"action":"resize","width":680,"height":500}),
        );
        assert_eq!(native_rect(fixture.handles.window).width, 680);
        client.tool("window_control", json!({"target":target,"action":"hide"}));
        assert_eq!(
            // SAFETY: IsWindowVisible only reads state of the fixture's window handle, which is valid for the test's duration.
            unsafe { IsWindowVisible(fixture.handles.window as HWND) },
            0
        );
        client.tool("window_control", json!({"target":target,"action":"show"}));
        assert_ne!(
            // SAFETY: IsWindowVisible only reads state of the fixture's window handle, which is valid for the test's duration.
            unsafe { IsWindowVisible(fixture.handles.window as HWND) },
            0
        );
        client.tool(
            "window_control",
            json!({"target":target,"action":"minimize"}),
        );
        assert!(window.is_minimized().unwrap());
        client.tool(
            "window_control",
            json!({"target":target,"action":"maximize"}),
        );
        assert!(window.is_maximized().unwrap());
        client.tool(
            "window_control",
            json!({"target":target,"action":"minimize"}),
        );
        client.tool(
            "window_control",
            json!({"target":target,"action":"restore"}),
        );
        assert!(!window.is_minimized().unwrap() && window.is_maximized().unwrap());
        client.tool(
            "window_control",
            json!({"target":target,"action":"move","x":200,"y":150}),
        );
        client.tool(
            "window_control",
            json!({"target":target,"action":"resize","width":640,"height":480}),
        );
        let captured = client.raw_tool("capture", json!({"target":target}));
        assert_eq!(captured["isError"], false, "{captured}");
        let data = base64::engine::general_purpose::STANDARD
            .decode(captured["content"][1]["data"].as_str().unwrap())
            .unwrap();
        let image = image::load_from_memory(&data).unwrap();
        let metadata: serde_json::Value =
            serde_json::from_str(captured["content"][0]["text"].as_str().unwrap()).unwrap();
        let id = metadata["capture_id"].as_str().unwrap();
        // Captures omit invisible DWM resize borders. All image coordinates
        // below are relative to the reported physical region.
        let bounds = capture_bounds(&metadata);
        let outer = window.box_rect().unwrap();
        assert_eq!(outer, Rect::new(200, 150, 640, 480));
        assert_eq!(outer.intersect(&bounds), Some(bounds));
        assert_eq!(
            (image.width(), image.height()),
            (bounds.width as u32, bounds.height as u32)
        );
        let button = autogui::center(native_rect(fixture.handles.button));
        // Position first so the observed baseline includes the button hover state.
        gui.move_to_xy(button.x, button.y).unwrap();
        // Windows themed hover transitions must finish before taking the proof.
        std::thread::sleep(Duration::from_millis(250));
        let rejected = client.raw_tool(
            "click_at",
            json!({"target":target,"capture_id":id,"x":bounds.width,"y":0}),
        );
        assert_eq!(rejected["isError"], true);
        let rejected = client.raw_tool("click_at", json!({"target":target,"capture_id":id,"x":button.x-bounds.left,"y":button.y-bounds.top}));
        assert_eq!(
            rejected["isError"], true,
            "failed attempts consume the proof"
        );
        let captured = client.tool("capture", json!({"target":target}));
        let args = json!({"target":target,"capture_id":captured["capture_id"],"x":button.x-bounds.left,"y":button.y-bounds.top});
        let before = fixture.clicks.load(Ordering::SeqCst);
        client.tool("click_at", args.clone());
        wait_until(|| fixture.clicks.load(Ordering::SeqCst) == before + 1);
        assert_eq!(
            client.raw_tool("click_at", args)["isError"],
            true,
            "proof cannot be replayed"
        );
        let captured = client.tool("capture", json!({"target":target}));
        let original_label = native_text(fixture.handles.button);
        // SAFETY: `wide(..)` yields a NUL-terminated buffer that lives until the end of the statement, and the handle is the
        // fixture's live button.
        unsafe {
            SetWindowTextW(
                fixture.handles.button as HWND,
                wide("Changed pixels").as_ptr(),
            );
            UpdateWindow(fixture.handles.button as HWND);
        }
        assert_eq!(client.raw_tool("click_at", json!({"target":target,"capture_id":captured["capture_id"],"x":button.x-bounds.left,"y":button.y-bounds.top}))["isError"], true);
        assert_eq!(fixture.clicks.load(Ordering::SeqCst), before + 1);
        // SAFETY: `wide(..)` yields a NUL-terminated buffer that lives until the end of the statement, and the handle is the
        // fixture's live button.
        unsafe {
            SetWindowTextW(
                fixture.handles.button as HWND,
                wide(&original_label).as_ptr(),
            );
            UpdateWindow(fixture.handles.button as HWND);
        }
        // A geometry change outside MCP must reject input without another click.
        let captured = client.tool("capture", json!({"target":target}));
        window.move_to(210, 150).unwrap();
        assert_eq!(
            client.raw_tool(
                "click_at",
                json!({"target":target,"capture_id":captured["capture_id"],"x":20,"y":20})
            )["isError"],
            true
        );
        assert_eq!(fixture.clicks.load(Ordering::SeqCst), before + 1);
        window.move_to(200, 150).unwrap();
        let captured = client.tool("capture", json!({"target":target}));
        window.hide().unwrap();
        assert_eq!(
            client.raw_tool(
                "click_at",
                json!({"target":target,"capture_id":captured["capture_id"],"x":20,"y":20})
            )["isError"],
            true
        );
        assert_eq!(fixture.clicks.load(Ordering::SeqCst), before + 1);
        window.show().unwrap();
        window.activate().unwrap();
        let wheel_point = autogui::Point::new(bounds.right() - 40, bounds.bottom() - 40);
        gui.move_to_xy(wheel_point.x, wheel_point.y).unwrap();
        for horizontal in [false, true] {
            let captured = client.tool("capture", json!({"target":target}));
            let before = SCROLL_EVENTS.load(Ordering::SeqCst);
            client.tool("scroll", json!({"target":target,"capture_id":captured["capture_id"],"x":wheel_point.x-bounds.left,"y":wheel_point.y-bounds.top,"clicks":-3,"horizontal":horizontal}));
            wait_until(|| SCROLL_EVENTS.load(Ordering::SeqCst) > before);
        }
        // Hover-only move and cursor readback; cursor_position keeps the proof.
        let captured = client.tool("capture", json!({"target":target}));
        let at = client.tool("cursor_position", json!({}));
        assert!(at["x"].is_i64() && at["y"].is_i64(), "{at}");
        client.tool("pointer_move", json!({"target":target,"capture_id":captured["capture_id"],"x":wheel_point.x-bounds.left,"y":wheel_point.y-bounds.top}));
        let at = client.tool("cursor_position", json!({}));
        assert_eq!(
            (at["x"].as_i64(), at["y"].as_i64()),
            (
                Some(i64::from(wheel_point.x)),
                Some(i64::from(wheel_point.y))
            )
        );
        // Drag across an empty client area ends at the second point with the button released.
        let captured = client.tool("capture", json!({"target":target}));
        let drag_end = autogui::Point::new(wheel_point.x - 30, wheel_point.y - 10);
        let dragged = client.tool("drag", json!({"target":target,"capture_id":captured["capture_id"],"x":wheel_point.x-bounds.left,"y":wheel_point.y-bounds.top,"to_x":drag_end.x-bounds.left,"to_y":drag_end.y-bounds.top,"duration_ms":100}));
        assert_eq!(dragged["dragged"], true);
        let at = client.tool("cursor_position", json!({}));
        assert_eq!(
            (at["x"].as_i64(), at["y"].as_i64()),
            (Some(i64::from(drag_end.x)), Some(i64::from(drag_end.y)))
        );
        assert_eq!(
            // SAFETY: GetAsyncKeyState takes a virtual-key code by value and reads global key state; no pointers.
            unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON)) } as u16 & 0x8000,
            0,
            "drag left the button pressed"
        );
        // Screen-level proof: display_capture then click_at with display, not target.
        let displays = client.tool("displays_list", json!({}));
        let primary = displays["displays"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["primary"] == true)
            .unwrap()["display"]
            .as_str()
            .unwrap()
            .to_owned();
        gui.move_to_xy(button.x, button.y).unwrap();
        std::thread::sleep(Duration::from_millis(250));
        let region = json!({"left":bounds.left,"top":bounds.top,"width":bounds.width,"height":bounds.height});
        // Reuse a scaled, cropped display capture without returning image bytes.
        // The button is stable here, and its label is under fixture control.
        let b = native_rect(fixture.handles.button);
        let strip = json!({"left":bounds.left, "top":b.top,"width":bounds.width,"height":b.height});
        assert!(bounds.width > 256);
        let stable = client.tool("run", json!({"settle_ms":0,"steps":[
            {"tool":"display_capture","arguments":{"display":primary,"region":strip,"max_width":256}},
            {"tool":"wait_change","arguments":{"display":primary,"capture_id":"$last","timeout":0}}
        ]}));
        assert_eq!(stable["results"][1]["result"]["changed"], false, "{stable}");
        let used = &stable["results"][0]["result"]["capture_id"];
        assert!(used.is_string());
        assert_eq!(
            client.raw_tool(
                "click_at",
                json!({"display":primary,"capture_id":used,"x":1,"y":1})
            )["isError"],
            true
        );
        let baseline = client.tool(
            "display_capture",
            json!({"display":primary,"region":strip,"max_width":256}),
        );
        let label = native_text(fixture.handles.button);
        let relabel = |value: &str| {
            // SAFETY: the fixture owns the live button and wide provides a NUL-terminated buffer for this call.
            unsafe {
                SetWindowTextW(fixture.handles.button as HWND, wide(value).as_ptr());
                UpdateWindow(fixture.handles.button as HWND);
            }
        };
        relabel("New label for comparison");
        let changed = client.tool(
            "wait_change",
            json!({
                "display":primary,"capture_id":baseline["capture_id"],"threshold":0.001,"timeout":1
            }),
        );
        relabel(&label);
        assert_eq!(changed["changed"], true, "{changed}");
        assert!(changed["ratio"].as_f64().unwrap() >= 0.001);
        std::thread::sleep(Duration::from_millis(100));
        let shot = client.tool(
            "display_capture",
            json!({"display":primary,"region":region}),
        );
        assert_eq!(
            client.raw_tool("click_at", json!({"target":target,"capture_id":shot["capture_id"],"x":button.x-bounds.left,"y":button.y-bounds.top}))["isError"],
            true,
            "a display proof must not be usable with a window target"
        );
        let shot = client.tool(
            "display_capture",
            json!({"display":primary,"region":region}),
        );
        let before = fixture.clicks.load(Ordering::SeqCst);
        client.tool("click_at", json!({"display":primary,"capture_id":shot["capture_id"],"x":button.x-bounds.left,"y":button.y-bounds.top}));
        wait_until(|| fixture.clicks.load(Ordering::SeqCst) == before + 1);
        window.activate().unwrap();
        let count = fixture.clicks.load(Ordering::SeqCst);
        let cancelled = client.cancelled_tool(
            "locate",
            json!({"target":target,"template":template_path,"exact":true,"scale":2,"timeout":30}),
        );
        assert_eq!(cancelled["isError"], true, "{cancelled}");
        assert!(
            cancelled["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("cancelled"),
            "{cancelled}"
        );
        // The template is the unfocused, unhovered button. Restore the same
        // visual state as the CLI check before matching it again.
        let edit = autogui::center(native_rect(fixture.handles.edit));
        assert!(window.is_active().unwrap());
        gui.click_xy(edit.x, edit.y).unwrap();
        std::thread::sleep(Duration::from_millis(250));
        let full = client.tool(
            "locate",
            json!({"target":target,"template":template_path,"confidence":0.95,"timeout":2}),
        );
        let region = full["rect"].clone();
        let scoped = json!({"target":target,"template":template_path,"region":region,"confidence":0.95,"timeout":2});
        assert_eq!(client.tool("locate", scoped.clone())["rect"], region);
        let mut outside = scoped.clone();
        outside["region"]["left"] = json!(-100000);
        let failed = client.raw_tool("click_image", outside);
        assert_eq!(failed["structuredContent"]["code"], "invalid_argument");
        assert_eq!(fixture.clicks.load(Ordering::SeqCst), count);
        assert_eq!(client.tool("click_image", scoped)["rect"], region);
        wait_until(|| fixture.clicks.load(Ordering::SeqCst) == count + 1);
        let edit = autogui::center(native_rect(fixture.handles.edit));
        gui.click_xy(edit.x, edit.y).unwrap();
        client.tool("hotkey", json!({"target":target,"keys":["ctrl","a"]}));
        client.tool(
            "type_text",
            json!({"target":target,"text":"MCP 原生 DLL 驗證完成"}),
        );
        wait_until(|| native_text(fixture.handles.edit) == "MCP 原生 DLL 驗證完成");
        client.tool("hotkey", json!({"target":target,"keys":["ctrl","a"]}));
        let long_text = "中🙂Rust123".repeat(125);
        let before_chars = EDIT_CHAR_EVENTS.load(Ordering::SeqCst);
        let started = Instant::now();
        client.tool("type_text", json!({"target":target,"text":long_text}));
        let dispatched = started.elapsed();
        // SendInput queues events; receipt by the application is asynchronous.
        while native_text(fixture.handles.edit) != long_text {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "long text not received: {} of {} UTF16 WM_CHAR events; actual scalar length {}",
                EDIT_CHAR_EVENTS.load(Ordering::SeqCst) - before_chars,
                long_text.encode_utf16().count(),
                native_text(fixture.handles.edit).chars().count()
            );
            std::thread::sleep(Duration::from_millis(25));
        }
        println!(
            "PASS long Unicode text: {} scalars dispatched in {:?}, received in {:?}",
            long_text.chars().count(),
            dispatched,
            started.elapsed()
        );
        // Discovery filters and waiting refresh targets with process metadata.
        let listed = client.tool("windows_list", json!({"title":title,"titled_only":true}));
        assert_eq!(listed["windows"][0]["pid"], std::process::id());
        assert!(listed["windows"][0]["class"].is_string(), "{listed}");
        let process = listed["windows"][0]["process"].as_str().unwrap().to_owned();
        let by_process = client.tool("windows_list", json!({"process":process}));
        assert!(!by_process["windows"].as_array().unwrap().is_empty());
        let waited = client.tool(
            "window_wait",
            json!({"title":title,"state":"present","timeout":2}),
        );
        assert_eq!(waited["windows"].as_array().unwrap().len(), 1);
        let target = waited["windows"][0]["target"].as_str().unwrap().to_owned();
        let missing = client.raw_tool(
            "window_wait",
            json!({"title":"autogui never matching title 7f3a","state":"present","timeout":0.3}),
        );
        assert_eq!(missing["isError"], true);
        assert!(
            client.raw_tool("hotkey", json!({"target":target,"keys":["notakey"]}))["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("unknown key")
        );
        println!(
            "PASS MCP via lazy DLL: lifecycle, scoped/stale targets, Win32 move/resize/hide/show/minimize/maximize/restore, PNG, locate/click receipt, pointer move/drag/display proof, window_wait, hotkey and Unicode text"
        );
        Some((client, target))
    } else {
        None
    };

    if let Ok(directory) = std::env::var("AUTOGUI_EVIDENCE_DIR") {
        std::fs::create_dir_all(&directory).unwrap();
        gui.screenshot_region(window.box_rect().unwrap())
            .unwrap()
            .save(std::path::Path::new(&directory).join("fixture-window.png"))
            .unwrap();
        template
            .save(std::path::Path::new(&directory).join("fixture-template.png"))
            .unwrap();
    }
    // A cleared title must not be replaced by a stale cached title.
    // SAFETY: `wide("")` yields a NUL-terminated buffer that lives until the end of the statement, and the handle is the
    // fixture's live window.
    unsafe {
        SetWindowTextW(fixture.handles.window as HWND, wide("").as_ptr());
    }
    assert_eq!(window.title().unwrap(), "");
    assert_ne!(
        // SAFETY: Plain FFI query/compare of DPI contexts on the test thread; both arguments are valid context values and no
        // pointers are involved.
        unsafe {
            AreDpiAwarenessContextsEqual(
                GetThreadDpiAwarenessContext(),
                DPI_AWARENESS_CONTEXT_UNAWARE,
            )
        },
        0,
        "library restored caller DPI context"
    );
    fixture.restore_desktop();
    #[cfg(feature = "agent")]
    if let Some((client, target)) = mcp_session.as_mut() {
        let result = client.tool(
            "window_control",
            serde_json::json!({"target":target,"action":"close"}),
        );
        assert_eq!(result["close_requested"], true);
    } else {
        window.close().unwrap();
    }
    #[cfg(not(feature = "agent"))]
    window.close().unwrap();
    // Destroying the legacy EDIT after a long Unicode run can finish later than
    // short click receipts; WM_CLOSE is explicitly an asynchronous request.
    let closing = Instant::now();
    // SAFETY: IsWindow takes only a handle value and safely reports whether it still identifies a window.
    while unsafe { IsWindow(fixture.handles.window as HWND) } != 0 {
        assert!(
            closing.elapsed() < Duration::from_secs(30),
            "fixture did not finish WM_CLOSE"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(matches!(window.title(), Err(Error::WindowNotFound)));
    assert!(matches!(window.activate(), Err(Error::WindowNotFound)));
    // Fixture Drop joins its GUI thread and never closes another application's window.
}

#[cfg(feature = "agent")]
#[test]
#[ignore = "requires AUTOGUI_LIVE=1, AUTOGUI_DISPLAY and AUTOGUI_MCP_EXE; real input only to its own fixture"]
fn controls_own_app_on_selected_display() {
    use autogui::Display;
    use base64::Engine;
    use serde_json::json;
    assert_eq!(std::env::var("AUTOGUI_LIVE").ok().as_deref(), Some("1"));
    let name = std::env::var("AUTOGUI_DISPLAY").expect("select an explicit non-primary display");
    let executable = std::env::var("AUTOGUI_MCP_EXE").expect("provide a built CLI/MCP executable");
    let _caller_dpi = DpiScope::set(DPI_AWARENESS_CONTEXT_UNAWARE);
    let display = Display::all()
        .unwrap()
        .into_iter()
        .find(|d| d.name() == name)
        .unwrap();
    assert!(
        !display.is_primary(),
        "this fixture verifies a secondary display"
    );
    let bounds = display.bounds();
    let mut gui = AutoGui::new().unwrap();
    gui.settings_mut().pause = Duration::from_millis(10);
    let pointer = gui.position().unwrap();
    assert!(!gui.settings().failsafe_points.contains(&pointer));
    let title = format!("rsautogui virtual display fixture {}", std::process::id());
    let fixture = Fixture::open(&title, pointer);
    let window = gui.get_windows_with_title(&title).unwrap().remove(0);
    window.resize_to(640, 480).unwrap();
    let command = |args: &[&str]| {
        let result = std::process::Command::new(&executable)
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        println!("{}", String::from_utf8_lossy(&result.stdout).trim());
    };
    command(&["display", "move", &name, &title]);
    let region = window.box_rect().unwrap();
    assert_eq!(region.intersect(&bounds), Some(region));
    assert_eq!(region, native_rect(fixture.handles.window));
    window.activate().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    // Real SendInput quantization, including edge pixels, from an unaware caller.
    for x in [
        bounds.left,
        bounds.left + 1,
        bounds.left + bounds.width / 2,
        bounds.left + bounds.width - 2,
        bounds.left + bounds.width - 1,
    ] {
        for y in [
            bounds.top,
            bounds.top + 1,
            bounds.top + bounds.height / 2,
            bounds.top + bounds.height - 2,
            bounds.top + bounds.height - 1,
        ] {
            let point = Point::new(x, y);
            assert!(!gui.settings().failsafe_points.contains(&point));
            println!("Checking virtual display cursor {point:?}");
            gui.move_to_display(&display, point).unwrap();
            assert_eq!(gui.position().unwrap(), point);
        }
    }
    let button = native_rect(fixture.handles.button);
    let template = gui.screenshot_display_region(&display, button).unwrap();
    assert!(
        template
            .pixels
            .as_chunks::<3>()
            .0
            .iter()
            .any(|p| p != &template.pixels[..3])
    );
    let template_path = std::env::temp_dir().join(format!(
        "rsautogui-display-button-{}.png",
        std::process::id()
    ));
    let _temp = TempFile(template_path.clone());
    template.save(&template_path).unwrap();
    command(&[
        "locate",
        &title,
        template_path.to_str().unwrap(),
        "0.98",
        "2",
        "1",
        "--display",
        &name,
    ]);
    command(&[
        "click",
        &title,
        template_path.to_str().unwrap(),
        "0.98",
        "2",
        "1",
        "--display",
        &name,
    ]);
    {
        let _dpi = DpiScope::set(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let point = gui.position().unwrap();
        // SAFETY: WindowFromPoint takes a POINT by value and returns a handle that is only compared, not dereferenced.
        let hit = unsafe {
            WindowFromPoint(windows_sys::Win32::Foundation::POINT {
                x: point.x,
                y: point.y,
            })
        };
        println!(
            "After CLI: cursor={point:?}, button={:?}, button HWND={}, hit HWND={}, received={}",
            native_rect(fixture.handles.button),
            fixture.handles.button,
            hit as isize,
            fixture.clicks.load(Ordering::SeqCst)
        );
        if let Ok(directory) = std::env::var("AUTOGUI_EVIDENCE_DIR") {
            std::fs::create_dir_all(&directory).unwrap();
            gui.screenshot_display_region(&display, window.box_rect().unwrap())
                .unwrap()
                .save(std::path::Path::new(&directory).join("after-cli.png"))
                .unwrap();
        }
    }
    wait_until(|| fixture.clicks.load(Ordering::SeqCst) == 1);

    let mut client = mcp_client::Client::start(&executable);
    let list = client.tool("displays_list", json!({}));
    let selected = list["displays"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["device_name"] == name)
        .unwrap()["display"]
        .as_str()
        .unwrap()
        .to_owned();
    let windows = client.tool("windows_list", json!({"title":title}));
    assert_eq!(windows["windows"].as_array().unwrap().len(), 1);
    let target = windows["windows"][0]["target"].as_str().unwrap().to_owned();
    // Exercise movement from the primary display through MCP, independently of CLI.
    window.move_to(220, 180).unwrap();
    client.tool(
        "window_to_display",
        json!({"target":target,"display":selected}),
    );
    assert_eq!(
        window.box_rect().unwrap().intersect(&bounds),
        Some(window.box_rect().unwrap())
    );
    let captured = client.raw_tool("capture", json!({"target":target,"display":selected}));
    assert_eq!(captured["isError"], false, "{captured}");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(captured["content"][1]["data"].as_str().unwrap())
        .unwrap();
    let image = image::load_from_memory(&bytes).unwrap();
    assert_eq!((image.width(), image.height()), (640, 480));
    assert_eq!(
        client.raw_tool("capture", json!({"target":target}))["isError"],
        true,
        "default primary capture must not silently select another display"
    );
    assert_eq!(client.raw_tool("display_capture", json!({"display":selected,"region":{"left":bounds.left-1,"top":bounds.top,"width":2,"height":2}}))["isError"], true);
    // Focus and a move across different DPI monitors can change button pixels.
    // Observe the current control instead of treating an earlier frame as current.
    gui.move_to_display(
        &display,
        Point::new(
            bounds.left + bounds.width - 2,
            bounds.top + bounds.height - 2,
        ),
    )
    .unwrap();
    gui.screenshot_display_region(&display, native_rect(fixture.handles.button))
        .unwrap()
        .save(&template_path)
        .unwrap();
    client.tool("locate", json!({"target":target,"display":selected,"template":template_path,"confidence":0.98,"timeout":2}));
    client.tool("click_image", json!({"target":target,"display":selected,"template":template_path,"confidence":0.98,"timeout":2}));
    wait_until(|| fixture.clicks.load(Ordering::SeqCst) == 2);
    gui.click_display(&display, autogui::center(native_rect(fixture.handles.edit)))
        .unwrap();
    client.tool(
        "type_text",
        json!({"target":target,"text":"虛擬螢幕截圖與 MCP 點擊驗證完成"}),
    );
    wait_until(|| native_text(fixture.handles.edit) == "虛擬螢幕截圖與 MCP 點擊驗證完成");
    let full = client.raw_tool("display_capture", json!({"display":selected}));
    assert_eq!(full["isError"], false, "{full}");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(full["content"][1]["data"].as_str().unwrap())
        .unwrap();
    let image = image::load_from_memory(&bytes).unwrap();
    assert_eq!(
        (image.width(), image.height()),
        (bounds.width as u32, bounds.height as u32)
    );
    if let Ok(directory) = std::env::var("AUTOGUI_EVIDENCE_DIR") {
        std::fs::create_dir_all(&directory).unwrap();
        let directory = std::path::Path::new(&directory);
        std::fs::write(directory.join("virtual-display-mcp.png"), &bytes).unwrap();
        gui.screenshot_display_region(&display, window.box_rect().unwrap())
            .unwrap()
            .save(directory.join("virtual-display-app.png"))
            .unwrap();
        template
            .save(directory.join("virtual-display-button.png"))
            .unwrap();
        command(&[
            "display",
            "capture",
            &name,
            directory.join("virtual-display-cli.png").to_str().unwrap(),
        ]);
        std::fs::write(directory.join("result.json"), serde_json::to_vec_pretty(&json!({
            "status":"PASS", "device":name, "bounds":{"left":bounds.left,"top":bounds.top,"width":bounds.width,"height":bounds.height},
            "cursor_points_verified":25, "button_clicks_received":fixture.clicks.load(Ordering::SeqCst),
            "text_received":native_text(fixture.handles.edit), "interfaces":["library","CLI","MCP"]
        })).unwrap()).unwrap();
    }
    client.tool("displays_list", json!({}));
    assert_eq!(
        client.raw_tool("display_capture", json!({"display":selected}))["isError"],
        true
    );
    // Display references and window references have separate lifetimes.
    client.tool(
        "window_control",
        json!({"target":target,"action":"inspect"}),
    );
    assert_ne!(
        // SAFETY: Plain FFI query/compare of DPI contexts on the test thread; both arguments are valid context values and no
        // pointers are involved.
        unsafe {
            AreDpiAwarenessContextsEqual(
                GetThreadDpiAwarenessContext(),
                DPI_AWARENESS_CONTEXT_UNAWARE,
            )
        },
        0
    );
    println!(
        "PASS selected display: real pixels, 25 exact cursor positions, CLI/MCP clicks received, Unicode input, stale refs, bounds rejection and primary default preserved"
    );
}
