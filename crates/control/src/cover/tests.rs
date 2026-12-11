use super::fake::FakeTarget;
use super::*;
use std::time::{Duration, Instant};

const TARGET: isize = 0x1000;
const TARGET_THREAD: u32 = 77;
const OTHER_THREAD: u32 = 9;

/// An opaque, visible window of another app at `frame`.
fn layer(hwnd: isize, frame: Rect) -> Layer {
    Layer {
        hwnd,
        frame,
        visible: true,
        minimized: false,
        cloaked: false,
        excluded: false,
        owned_by_target: false,
        thread: OTHER_THREAD,
        kind: Kind::Other,
        layered: Layered::No,
    }
}

#[test]
fn sample_grid_stays_inside_the_region_and_clear_of_its_edges() {
    let region = Rect::new(-1000, 50, 1000, 601);
    let points = sample_points(region);
    assert_eq!(points.len(), 49);
    assert!(points.iter().all(|p| region.contains(p.x, p.y)));
    let xs: Vec<i32> = points.iter().map(|p| p.x).collect();
    let ys: Vec<i32> = points.iter().map(|p| p.y).collect();
    assert_eq!(xs.iter().min(), Some(&-976));
    assert_eq!(xs.iter().max(), Some(&-25));
    assert_eq!(ys.iter().min(), Some(&74));
    assert_eq!(ys.iter().max(), Some(&626));
    assert!(points.contains(&Point::new(-501, 350)));
    for (width, height, count) in [(1, 1, 1), (2, 1, 2), (10, 3, 2), (40, 33, 2), (60, 100, 49)] {
        let region = Rect::new(5, 7, width, height);
        let points = sample_points(region);
        assert_eq!(points.len(), count, "{width}x{height}");
        assert!(points.iter().all(|p| region.contains(p.x, p.y)));
        let mut unique = points.clone();
        unique.dedup();
        assert_eq!(unique, points);
    }
}

/// The z-order rules (review finding 1), with injected window lists.
#[test]
fn windows_in_front_cover_unless_hidden_excluded_transparent_or_the_targets_own() {
    let region = Rect::new(100, 200, 800, 500);
    let full = Rect::new(0, 0, 1200, 900);
    let covers = |l: Layer| covers(&l, TARGET_THREAD, region, Purpose::Capture);
    // An opaque window of another app in front, of any size.
    assert!(covers(layer(1, full)));
    // A 100x60 window between the hit-test grid points.
    assert!(covers(layer(1, Rect::new(260, 310, 100, 60))));
    // A strip inside the 24 px the grid leaves out at the edges.
    assert!(covers(layer(1, Rect::new(100, 680, 800, 20))));
    // Outside the region, or touching it only along an edge.
    assert!(!covers(layer(1, Rect::new(900, 200, 300, 500))));
    // Thinner than the sliver (an auto-hide taskbar's 2 px strip): ignored.
    assert!(!covers(layer(1, Rect::new(0, 697, 1200, 3))));
    assert!(covers(layer(1, Rect::new(0, 696, 1200, 4))));
    // Not drawn, or never in a capture (AutoGui's notice and marker).
    for hidden in [
        Layer {
            visible: false,
            ..layer(1, full)
        },
        Layer {
            minimized: true,
            ..layer(1, full)
        },
        Layer {
            cloaked: true,
            ..layer(1, full)
        },
        Layer {
            excluded: true,
            ..layer(1, full)
        },
    ] {
        assert!(!covers(hidden), "{hidden:?}");
    }
    // Layered: constant alpha counts unless 0, even when click-through.
    let alpha = |a| Layer {
        layered: Layered::Alpha(a),
        ..layer(1, full)
    };
    assert!(covers(alpha(255)));
    assert!(covers(alpha(1)));
    assert!(!covers(alpha(0)));
    assert!(covers(Layer {
        layered: Layered::Unblended,
        ..layer(1, full)
    }));
    // Per-pixel alpha is unknowable: fail closed, except system shadows and
    // the target's own thread.
    let per_pixel = Layer {
        layered: Layered::PerPixel,
        ..layer(1, full)
    };
    assert!(covers(per_pixel));
    assert!(!covers(Layer {
        kind: Kind::Shadow,
        ..per_pixel
    }));
    assert!(!covers(Layer {
        thread: TARGET_THREAD,
        ..per_pixel
    }));
    // The target's own windows: owned (anywhere on the GW_OWNER chain), or
    // an unowned menu, combo box list or tooltip of its UI thread.
    assert!(!covers(Layer {
        owned_by_target: true,
        ..layer(1, full)
    }));
    for kind in [Kind::Menu, Kind::ComboList, Kind::Tooltip] {
        assert!(!covers(Layer {
            kind,
            thread: TARGET_THREAD,
            ..layer(1, full)
        }));
        assert!(covers(Layer {
            kind,
            ..layer(1, full)
        }));
    }
    // Re-review finding 1: any other unowned window of the same thread,
    // framed or a frameless WS_POPUP (a second chat or account window of a
    // Qt, WPF, WinForms or Electron app), covers.
    assert!(covers(Layer {
        thread: TARGET_THREAD,
        ..layer(1, full)
    }));
    // An unknown target thread exempts nothing.
    assert!(super::covers(
        &Layer {
            kind: Kind::Menu,
            thread: 0,
            ..layer(1, full)
        },
        0,
        region,
        Purpose::Capture
    ));
    // Input points count any overlap, even one pixel.
    let point = Rect::new(150, 699, 1, 1);
    assert!(super::covers(
        &layer(1, Rect::new(0, 697, 1200, 3)),
        TARGET_THREAD,
        point,
        Purpose::Input
    ));
    // The first covering window is reported.
    let layers = [
        Layer {
            excluded: true,
            ..layer(1, full)
        },
        layer(2, Rect::new(260, 310, 100, 60)),
        layer(3, full),
    ];
    assert_eq!(
        covering_layer(&layers, TARGET_THREAD, region, Purpose::Capture).map(|l| l.hwnd),
        Some(2)
    );
    assert_eq!(
        covering_layer(&layers[..1], TARGET_THREAD, region, Purpose::Capture),
        None
    );
}

/// Re-review finding 2: a z-order walk that did not end (over MAX_LAYERS
/// windows, or a loop) refuses, even with no area to check.
#[test]
fn an_unfinished_z_order_walk_fails_closed() {
    let region = Rect::new(100, 200, 800, 500);
    for purpose in [Purpose::Capture, Purpose::Input] {
        assert!(walk_covers(None, TARGET_THREAD, &[region], purpose));
        assert!(walk_covers(None, TARGET_THREAD, &[], purpose));
        assert!(!walk_covers(Some(&[]), TARGET_THREAD, &[region], purpose));
    }
    let behind_nothing = [Layer {
        excluded: true,
        ..layer(1, region)
    }];
    assert!(!walk_covers(
        Some(&behind_nothing),
        TARGET_THREAD,
        &[region],
        Purpose::Capture
    ));
    let opaque = [layer(1, Rect::new(300, 300, 50, 50))];
    let areas = [Rect::new(0, 0, 10, 10), Rect::new(320, 320, 1, 1)];
    assert!(walk_covers(
        Some(&opaque),
        TARGET_THREAD,
        &areas,
        Purpose::Input
    ));
    assert!(!walk_covers(
        Some(&opaque),
        TARGET_THREAD,
        &areas[..1],
        Purpose::Input
    ));
}

#[test]
fn hit_tests_accept_only_the_target_and_its_own_windows() {
    let shows = |l: Layer| shows_target(Some(&l), TARGET, TARGET_THREAD, Purpose::Input);
    let any = Rect::new(0, 0, 10, 10);
    assert!(shows(layer(TARGET, any)));
    assert!(shows(Layer {
        owned_by_target: true,
        ..layer(2, any)
    }));
    // A native combo box dropdown: owned by no one, on the target's thread.
    assert!(shows(Layer {
        kind: Kind::ComboList,
        thread: TARGET_THREAD,
        ..layer(2, any)
    }));
    assert!(shows(Layer {
        kind: Kind::Menu,
        thread: TARGET_THREAD,
        ..layer(2, any)
    }));
    assert!(shows(Layer {
        kind: Kind::Tooltip,
        thread: TARGET_THREAD,
        ..layer(2, any)
    }));
    // Re-review finding 1: another unowned window of the same thread.
    assert!(!shows(Layer {
        thread: TARGET_THREAD,
        ..layer(2, any)
    }));
    assert!(!shows(layer(3, any)));
    assert!(!shows(Layer {
        thread: TARGET_THREAD,
        ..layer(3, any)
    }));
    assert!(!shows(Layer {
        kind: Kind::Menu,
        ..layer(3, any)
    }));
    assert!(!shows_target(None, TARGET, TARGET_THREAD, Purpose::Capture));
    // Excluded from capture: fine for a capture, not where a click lands.
    let excluded = Layer {
        excluded: true,
        ..layer(3, any)
    };
    assert!(shows_target(
        Some(&excluded),
        TARGET,
        TARGET_THREAD,
        Purpose::Capture
    ));
    assert!(!shows(excluded));
}

/// Injected hit tests stand in for WindowFromPoint.
#[test]
fn the_grid_finds_a_window_hit_tested_in_front() {
    let region = Rect::new(100, 100, 1600, 900);
    let points = sample_points(region);
    let hit = |cover: Rect, front: Option<Layer>| {
        first_covered(&points, TARGET, TARGET_THREAD, Purpose::Capture, |p| {
            if cover.contains(p.x, p.y) {
                front
            } else {
                Some(layer(TARGET, region))
            }
        })
    };
    let other = Some(layer(3, region));
    assert_eq!(hit(Rect::new(0, 0, 0, 0), other), None);
    assert!(hit(Rect::new(0, 0, 640, 1080), other).is_some());
    let toast = Rect::new(1350, 890, 360, 100);
    assert!(toast.contains(hit(toast, other).unwrap().x, 975));
    let dialog = Layer {
        owned_by_target: true,
        ..layer(2, region)
    };
    assert_eq!(hit(Rect::new(500, 300, 400, 300), Some(dialog)), None);
    assert!(hit(Rect::new(0, 0, 400, 400), None).is_some());
}

#[test]
fn visible_frame_prefers_dwm_bounds_inside_the_window_rect() {
    let maximized = Rect::new(-8, -8, 1936, 1056);
    let frame = Rect::new(0, 0, 1920, 1040);
    assert_eq!(visible_frame(Some(frame), maximized), frame);
    let normal = Rect::new(93, 50, 814, 607);
    assert_eq!(
        visible_frame(Some(Rect::new(100, 50, 800, 600)), normal),
        Rect::new(100, 50, 800, 600)
    );
    for bad in [
        None,
        Some(Rect::new(100, 50, 0, 600)),
        Some(Rect::new(90, 50, 800, 600)),
        Some(Rect::new(2000, 2000, 10, 10)),
    ] {
        assert_eq!(visible_frame(bad, normal), normal, "{bad:?}");
    }
}

/// The capture path (MCP `capture`, `vision_ask`, CLI `capture`) checks
/// before reading and again after (review finding 4).
#[test]
fn a_capture_checks_coverage_before_and_after_reading() {
    let mut gui = AutoGui::with_fake(autogui::FakeBackend::new(200, 150));
    let bounds = Rect::new(10, 20, 120, 90);
    let (b, region) = visible_geometry(&gui, &FakeTarget::new(bounds, None), None).unwrap();
    assert_eq!((b, region), (bounds, bounds));
    for covered_on in [1, 2] {
        let target = FakeTarget::new(bounds, Some(covered_on));
        assert!(matches!(
            read_uncovered(&mut gui, &target, None, region),
            Err(Error::PermissionDenied(COVERED_CAPTURE))
        ));
        assert_eq!(target.checks.get(), covered_on);
    }
    let target = FakeTarget::new(bounds, None);
    let frame = read_uncovered(&mut gui, &target, None, region).unwrap();
    assert_eq!((frame.width, frame.height), (120, 90));
    assert_eq!(target.checks.get(), 2);
    let seen = target.seen.borrow();
    assert_eq!(
        seen[0],
        (vec![region], Purpose::Capture, sample_points(region))
    );
    // Points: every one is its own 1x1 area and counts any overlap.
    let points = [Point::new(15, 25), Point::new(100, 80)];
    let target = FakeTarget::new(bounds, None);
    require_points_shown(&target, &points, COVERED_IMAGE).unwrap();
    assert_eq!(
        target.seen.borrow()[0],
        (
            vec![Rect::new(15, 25, 1, 1), Rect::new(100, 80, 1, 1)],
            Purpose::Input,
            points.to_vec()
        )
    );
    // Off the selected screen: refused before any check.
    let outside = FakeTarget::new(Rect::new(500, 500, 10, 10), None);
    assert!(visible_geometry(&gui, &outside, None).is_err());
}

/// A window this test thread creates and destroys; it is shown only when
/// asked, never activated, and gets no input.
#[cfg(windows)]
struct TestWindow(windows_sys::Win32::Foundation::HWND);

#[cfg(windows)]
impl TestWindow {
    fn new(ex: u32, style: u32, rect: Rect, owner: isize, cloak: bool, show: bool) -> Self {
        use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, SW_SHOWNOACTIVATE, ShowWindow,
        };
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        // SAFETY: `class` is a NUL-terminated UTF-16 buffer that outlives
        // the call; null title, menu, instance and param are allowed and
        // `owner` is null or a live window of this thread.
        let hwnd = unsafe {
            CreateWindowExW(
                ex,
                class.as_ptr(),
                std::ptr::null(),
                style | SS_NOTIFY,
                rect.left,
                rect.top,
                rect.width,
                rect.height,
                owner as _,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        assert!(!hwnd.is_null());
        let window = Self(hwnd);
        // SAFETY: `hwnd` is this thread's live window; `one` is a valid
        // 4-byte BOOL for DWMWA_CLOAK and outlives the call.
        unsafe {
            if cloak {
                let one = 1i32;
                let hr =
                    DwmSetWindowAttribute(hwnd, DWMWA_CLOAK as u32, (&one as *const i32).cast(), 4);
                assert_eq!(hr, 0);
            }
            if show {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
        window
    }
}

#[cfg(windows)]
impl Drop for TestWindow {
    fn drop(&mut self) {
        // SAFETY: created by this test thread and destroyed once, here.
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(self.0) };
    }
}

/// SS_NOTIFY: a STATIC without it answers HTTRANSPARENT to hit tests.
#[cfg(windows)]
const SS_NOTIFY: u32 = 0x100;

/// Physical pixels on this test thread (created windows and rects agree).
#[cfg(windows)]
fn physical_pixels() {
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
    };
    // SAFETY: changes only this test thread's DPI context, like DpiGuard.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// A hidden captioned window: GetWindowRect includes the invisible resize
/// borders, the visible frame does not (live B2). Nothing is shown.
#[cfg(windows)]
#[test]
fn visible_frame_of_a_captioned_window_drops_the_invisible_borders() {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowRect, WS_OVERLAPPEDWINDOW};
    physical_pixels();
    let rect = Rect::new(300, 300, 400, 300);
    let window = TestWindow::new(0, WS_OVERLAPPEDWINDOW, rect, 0, false, false);
    let mut r = RECT::default();
    // SAFETY: `r` is a live, writable RECT and the window is alive.
    assert_ne!(unsafe { GetWindowRect(window.0, &mut r) }, 0);
    let outer = Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
    assert_eq!(outer, rect);
    let Some(frame) = win::frame_bounds(window.0 as isize) else {
        return; // no DWM frame data: capture keeps GetWindowRect
    };
    let visible = visible_frame(Some(frame), outer);
    assert_eq!(visible, frame);
    assert_eq!(visible.top, outer.top, "{visible:?} in {outer:?}");
    assert!(visible.left > outer.left && visible.right() < outer.right());
    assert!(visible.bottom() < outer.bottom());
}

/// Hidden windows only: a native combo box's dropdown list is a top-level
/// `ComboLBox` owned by no one, on the creating thread (review finding 2);
/// an owned popup two owners away is still the target's (finding 5).
#[cfg(windows)]
#[test]
fn combo_lists_and_owner_chains_are_described_as_the_targets_own() {
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, SendMessageW, WS_CHILD, WS_POPUP, WS_VISIBLE,
    };
    /// COMBOBOXINFO (Win32_UI_Controls, not a feature of this crate).
    #[repr(C)]
    struct ComboBoxInfo {
        size: u32,
        item: RECT,
        button: RECT,
        state: u32,
        combo: HWND,
        edit: HWND,
        list: HWND,
    }
    const CB_GETCOMBOBOXINFO: u32 = 0x0164;
    physical_pixels();
    let parent = TestWindow::new(0, WS_POPUP, Rect::new(100, 200, 300, 200), 0, false, false);
    let class: Vec<u16> = "COMBOBOX\0".encode_utf16().collect();
    // SAFETY: `class` is a NUL-terminated UTF-16 buffer that outlives the
    // call; `parent.0` is this thread's live window and becomes the parent
    // (destroying it destroys the combo box).
    let combo = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            std::ptr::null(),
            WS_CHILD | WS_VISIBLE | 3, // CBS_DROPDOWNLIST
            10,
            10,
            200,
            200,
            parent.0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    assert!(!combo.is_null());
    // SAFETY: all-zero is a valid ComboBoxInfo (integers, rects, null
    // handles); `size` is set as the message requires.
    let mut info: ComboBoxInfo = unsafe { std::mem::zeroed() };
    info.size = std::mem::size_of::<ComboBoxInfo>() as u32;
    // SAFETY: `combo` is a live combo box of this thread (SendMessageW calls
    // its procedure directly) and `info` is a live, writable COMBOBOXINFO.
    let ok = unsafe { SendMessageW(combo, CB_GETCOMBOBOXINFO, 0, &mut info as *mut _ as isize) };
    assert_ne!(ok, 0);
    let target = parent.0 as isize;
    let thread = win::window_thread(target);
    let list = win::describe_for_test(info.list as isize, target);
    assert_eq!(list.kind, Kind::ComboList);
    assert!(!list.owned_by_target);
    assert_eq!(list.thread, thread);
    assert!(shows_target(Some(&list), target, thread, Purpose::Input));
    let region = Rect::new(0, 0, 4000, 4000);
    let shown = Layer {
        visible: true,
        frame: region,
        ..list
    };
    assert!(!covers(&shown, thread, region, Purpose::Capture));
    // dialog owned by the target, popup owned by the dialog
    let dialog = TestWindow::new(0, WS_POPUP, Rect::new(0, 0, 50, 50), target, false, false);
    let popup = TestWindow::new(
        0,
        WS_POPUP,
        Rect::new(0, 0, 20, 20),
        dialog.0 as isize,
        false,
        false,
    );
    assert!(win::describe_for_test(popup.0 as isize, target).owned_by_target);
    assert!(!win::describe_for_test(target, popup.0 as isize).owned_by_target);
}

/// A window on another thread with a message loop (stands in for another
/// app), physical pixels, shown without activation.
#[cfg(windows)]
struct Remote {
    thread: u32,
    join: Option<std::thread::JoinHandle<()>>,
}

#[cfg(windows)]
impl Remote {
    fn new(ex: u32, rect: Rect, alpha: Option<u8>, exclude: bool, cloak: bool) -> Self {
        use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, LWA_ALPHA, MSG,
            SW_SHOWNOACTIVATE, SetLayeredWindowAttributes, SetWindowDisplayAffinity, ShowWindow,
            TranslateMessage, WDA_EXCLUDEFROMCAPTURE, WS_POPUP,
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let join = std::thread::spawn(move || {
            physical_pixels();
            let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
            // SAFETY: `class` is a NUL-terminated UTF-16 buffer that outlives
            // the call; null parent, title, menu, instance and param are
            // allowed.
            let hwnd = unsafe {
                CreateWindowExW(
                    ex,
                    class.as_ptr(),
                    std::ptr::null(),
                    WS_POPUP | SS_NOTIFY,
                    rect.left,
                    rect.top,
                    rect.width,
                    rect.height,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            assert!(!hwnd.is_null());
            // SAFETY: `hwnd` is this thread's live window; `one` is a valid
            // 4-byte BOOL for DWMWA_CLOAK; `msg` is a live, writable MSG for
            // the loop, which ends on WM_QUIT before the window is destroyed
            // here, once.
            unsafe {
                if cloak {
                    let one = 1i32;
                    let hr = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_CLOAK as u32,
                        (&one as *const i32).cast(),
                        4,
                    );
                    assert_eq!(hr, 0);
                }
                if let Some(a) = alpha {
                    SetLayeredWindowAttributes(hwnd, 0, a, LWA_ALPHA);
                }
                if exclude {
                    assert_ne!(SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE), 0);
                }
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                tx.send(GetCurrentThreadId()).unwrap();
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                DestroyWindow(hwnd);
            }
        });
        let thread = rx.recv().unwrap();
        std::thread::sleep(Duration::from_millis(150));
        Self {
            thread,
            join: Some(join),
        }
    }
}

#[cfg(windows)]
impl Drop for Remote {
    fn drop(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
        // SAFETY: posts a plain WM_QUIT (no pointer payload) to the window
        // thread started above; it fails cleanly if that thread has ended.
        unsafe { PostThreadMessageW(self.thread, WM_QUIT, 0, 0) };
        if let Some(join) = self.join.take() {
            join.join().unwrap();
        }
    }
}

/// Real z-order walks and hit tests against windows this test creates; it
/// sends no input and changes no focus (no-activate windows, physical
/// pixels). Fails if another topmost window already covers
/// (100, 200)..(900, 700).
/// cargo test -p autogui-control-core covering_windows_on_the_real_desktop -- --ignored --nocapture
#[cfg(windows)]
#[test]
#[ignore = "shows no-activate topmost windows for about two seconds"]
fn covering_windows_on_the_real_desktop() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GW_HWNDLAST, GetTopWindow, GetWindow, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };
    physical_pixels();
    let gui = AutoGui::with_fake(autogui::FakeBackend::new(1, 1));
    let find = |hwnd: isize| {
        gui.get_all_windows()
            .unwrap()
            .into_iter()
            .find(|w| w.hwnd() == hwnd)
            .unwrap()
    };
    let quiet = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    let area = Rect::new(100, 200, 800, 500);
    let target = TestWindow::new(quiet, WS_POPUP, area, 0, false, true);
    let window = find(target.0 as isize);
    let bounds = window.visible_bounds().unwrap();
    assert_eq!(bounds, area);
    let capture = |w: &Window| require_region_shown(w, bounds, COVERED_CAPTURE).is_ok();
    assert!(capture(&window), "the target must start uncovered");
    let time = |label: &str, runs: u32, f: &dyn Fn()| {
        let start = Instant::now();
        for _ in 0..runs {
            f();
        }
        println!(
            "{label}: {:.3} ms",
            start.elapsed().as_secs_f64() * 1000.0 / f64::from(runs)
        );
    };
    time(
        "capture coverage check (z-order + 49 hit tests)",
        20,
        &|| {
            require_region_shown(&window, bounds, COVERED_CAPTURE).unwrap();
        },
    );
    time("z-order walk from the target", 50, &|| {
        win::layers_above(window.hwnd()).unwrap();
    });
    // SAFETY: GetTopWindow(null) and GetWindow take handle values only.
    let bottom = unsafe { GetWindow(GetTopWindow(std::ptr::null_mut()), GW_HWNDLAST) } as isize;
    let all = win::layers_above(bottom).unwrap();
    time(
        &format!("z-order walk of the whole desktop ({} visible)", all.len()),
        20,
        &|| {
            win::layers_above(bottom).unwrap();
        },
    );
    let input = |p: Point| require_points_shown(&window, &[p], COVERED_IMAGE).is_ok();
    let full = Rect::new(0, 0, 1200, 900);
    let tool = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    for (label, ex, rect, alpha, exclude, cloak, allowed) in [
        ("opaque topmost", quiet, full, None, false, false, false),
        (
            "click-through layered alpha 255",
            quiet | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            full,
            Some(255),
            false,
            false,
            false,
        ),
        (
            "click-through layered alpha 0",
            quiet | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            full,
            Some(0),
            false,
            false,
            true,
        ),
        (
            "per-pixel layered (no attributes)",
            quiet | WS_EX_LAYERED,
            full,
            None,
            false,
            false,
            false,
        ),
        (
            "small 100x60 between grid points",
            quiet,
            Rect::new(260, 310, 100, 60),
            None,
            false,
            false,
            false,
        ),
        (
            "WDA_EXCLUDEFROMCAPTURE opaque",
            quiet,
            full,
            None,
            true,
            false,
            true,
        ),
        ("cloaked opaque", quiet, full, None, false, true, true),
        (
            "opaque, not topmost (behind)",
            tool,
            full,
            None,
            false,
            false,
            true,
        ),
    ] {
        let _front = Remote::new(ex, rect, alpha, exclude, cloak);
        let ok = capture(&window);
        println!(
            "{label}: capture {}",
            if ok { "allowed" } else { "refused" }
        );
        assert_eq!(ok, allowed, "{label}");
    }
    {
        let _front = Remote::new(quiet, Rect::new(500, 200, 400, 500), None, false, false);
        assert!(!input(Point::new(700, 450)), "covered input point");
        assert!(input(Point::new(300, 450)), "uncovered input point");
    }
    // Re-review finding 1: an unowned, frameless WS_POPUP window of the
    // target's own thread (another window of the same app) is refused.
    {
        let _same = TestWindow::new(quiet, WS_POPUP, full, 0, false, true);
        let ok = capture(&window);
        println!(
            "same-thread unowned WS_POPUP: capture {}",
            if ok { "allowed" } else { "refused" }
        );
        assert!(!ok, "same-thread unowned WS_POPUP");
        assert!(
            !input(Point::new(500, 450)),
            "same-thread unowned WS_POPUP input"
        );
    }
    // Owned by the target: the owner rule allows it.
    let _owned = TestWindow::new(quiet, WS_POPUP, full, target.0 as isize, false, true);
    assert!(capture(&window), "owned by the target");
}
