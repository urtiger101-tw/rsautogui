# autogui-rs 規格書（給 Grok Build）

版本：1.0  
日期：2026-09-26  
對齊對象：PyAutoGUI 0.9.x + PyScreeze locate API + PyGetWindow Win32 視窗 API  
交付物：可編譯的 Rust library crate `autogui`，不是 Python binding（PyO3 列為 v2，本規格不實作）

本文件是唯一行為來源。與 PyAutoGUI 文件衝突時，以「本文件明確寫下的差異」為準；未寫差異則對齊 PyAutoGUI。

---

## 1. 目標與非目標

### 1.1 目標

用 Rust 提供與 PyAutoGUI 同等的桌面自動化：

1. 滑鼠：移動、點擊、拖曳、滾輪、按住/放開，含 duration + tween。
2. 鍵盤：打字、單鍵、組合鍵、按住/放開。
3. 安全：FAILSAFE 四角中斷、每次呼叫後 PAUSE。
4. 螢幕：主螢幕尺寸、滑鼠座標、截圖、讀像素、顏色比對。
5. 找圖：在螢幕或既有圖上找模板，支援 region / grayscale / confidence。
6. **Windows 視窗控制（v1 必做）**：列舉、標題搜尋、啟用、最大/最小/還原、移動、縮放、關閉。

### 1.2 非目標（v1 禁止實作）

- `alert` / `confirm` / `prompt` 訊息框
- OCR
- 鍵盤 hook / keylogging（0.3.0 起仍禁止 `SetWindowsHookEx` 與任何按鍵記錄）
- 讀目前按鍵狀態，**唯一例外**：§19 固定的緊急停止組合鍵 Ctrl+Alt+F12，只以 `GetAsyncKeyState` 讀這三個 VK，從不記錄
- 多螢幕虛擬桌面座標（僅主螢幕）
- Android / iOS
- macOS / Linux 視窗控制（API 要存在，執行時回 `UnsupportedPlatform`）
- 與 PyAutoGUI 函式名稱 100% snake_case 以外的別名洪水
- 遊戲手把 / HID 虛擬裝置

### 1.3 成功標準

在 Windows 10/11 上，下列腳本語意可對應 PyAutoGUI：

```text
size() → 主螢幕寬高
move_to(100, 150, duration=0.5)
click()
write("Hello", interval=0.05)
hotkey(["ctrl", "c"])
box = locate_on_screen("button.png", confidence=0.9)
click_image("button.png")
wins = get_windows_with_title("Notepad")
wins[0].activate(); wins[0].resize_to(800, 600)
```

Linux/macOS：輸入 + 截圖 + 找圖必須能編過；視窗方法編過但呼叫失敗。

---

## 2. 平台矩陣

| 能力 | Windows | macOS | Linux X11 | Linux Wayland |
|---|---|---|---|---|
| 滑鼠鍵盤 | 必做 | 必做（需 Accessibility） | 必做 | Best-effort；失敗回明確錯誤 |
| 截圖 | 必做 | 必做 | 必做 | 必做（權限不足則錯誤） |
| 找圖 | 必做 | 必做 | 必做 | 必做 |
| 視窗控制 | **必做** | 回 UnsupportedPlatform | 同左 | 同左 |
| Fail-safe / pause | 必做 | 必做 | 必做 | 必做 |

Windows 視窗後端必須使用 Win32：

- `EnumWindows` / `IsWindowVisible` / `GetWindowTextW`
- `GetForegroundWindow` / `SetForegroundWindow` / `ShowWindow`
- `GetWindowRect` / `SetWindowPos`
- `IsIconic` / `IsZoomed`
- `PostMessageW(WM_CLOSE)`
- 必要時 `AttachThreadInput` 處理前景鎖定

不得依賴 Python、PowerShell 或外部 exe 操作視窗。

---

## 3. Crate 與 features

```toml
[package]
name = "autogui"
version = "0.1.0"
edition = "2024"
license = "MIT"
description = "PyAutoGUI-compatible desktop automation in Rust"
```

Features：

| feature | 預設 | 作用 |
|---|---|---|
| `locate` | 開 | `image` crate 精確模板比對 |
| `opencv` | 關 | `confidence` 模糊比對；沒開卻傳 confidence → `Error::FeatureDisabled` |
| `windows-extra` | Win 自動 | 僅文件用，不改變 API |
| `uia` | 關（`autogui-control-core` / runtime 預設開） | Windows UI Automation（§18）；沒開 → `Error::FeatureDisabled("uia")` |

依賴建議（可等價替換，但公開 API 不變）：

- `enigo`
- `xcap`（或 `screenshots`）
- `image`
- `thiserror`
- `windows-sys`（target_os = windows；Win32、剪貼簿、緊急停止）
- `windows`（target_os = windows，optional，僅 feature `uia` 的 COM）
- 可選：`opencv`（feature `opencv`）

---

## 4. 座標、型別、錯誤

### 4.1 座標系

- 原點：主螢幕左上 `(0, 0)`
- X 向右增加，Y 向下增加
- 單位：實體像素（不要自動除 Retina scale；截圖與點擊必須同一座標系）
- 型別：`i32`

### 4.2 公開型別

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point { pub x: i32, pub y: i32 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size { pub width: i32, pub height: i32 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Box {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb { pub r: u8, pub g: u8, pub b: u8 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton { Left, Middle, Right }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollDirection { Vertical, Horizontal }

pub fn center(b: Box) -> Point; // (left + width/2, top + height/2)
```

`Box` 必須能轉成 region `(left, top, width, height)`。

### 4.3 錯誤

```rust
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("fail-safe triggered at corner {0:?}")]
    FailSafe(Point),
    #[error("image not found")]
    ImageNotFound,
    #[error("unsupported platform")]
    UnsupportedPlatform,
    #[error("feature disabled: {0}")]
    FeatureDisabled(&'static str),
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),
    #[error("permission denied: {0}")]
    PermissionDenied(&'static str),
    #[error("window not found")]
    WindowNotFound,
    #[error("input backend: {0}")]
    Input(String),
    #[error("screenshot: {0}")]
    Screenshot(String),
    #[error("ui element not found")]
    ElementNotFound,                 // §18
    #[error("{0} ui elements match; narrow the selector")]
    AmbiguousElement(usize),         // §18
    #[error("stopped by the emergency stop chord (Ctrl+Alt+F12)")]
    Stopped,                         // §19
    #[error("clipboard: {0}")]
    Clipboard(String),               // §20
    #[error("ui automation: {0}")]
    Uia(String),                     // §18
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
```

找圖找不到：**回傳 `Err(Error::ImageNotFound)`**，不要回 `Ok(None)`（對齊 PyAutoGUI ≥ 0.9.41 預設）。  
另提供：

```rust
impl AutoGui {
    pub fn set_raise_image_not_found(&mut self, yes: bool);
}
```

`false` 時 locate 類改回 `Ok(None)` / 空 Vec。

### 4.4 Settings

不要用行程級可變全域當唯一入口。主 API 是 `AutoGui` 實例。

```rust
pub struct Settings {
    pub pause: Duration,          // 預設 100ms
    pub failsafe: bool,           // 預設 true
    pub failsafe_points: Vec<Point>, // 預設主螢幕四角
    pub minimum_duration: Duration,  // 預設 0；duration 小於此視為瞬間移動
    pub darwin_catch_up: Duration,   // 預設 10ms；僅 macOS 在事件後額外睡
}

impl Default for Settings { /* 如上 */ }

pub struct AutoGui { /* 私有 */ }

impl AutoGui {
    pub fn new() -> Result<Self>;
    pub fn with_settings(settings: Settings) -> Result<Self>;
    pub fn settings(&self) -> &Settings;
    pub fn settings_mut(&mut self) -> &mut Settings;
}
```

每次 **會送出輸入、截圖、改視窗、找圖掃描** 的公開方法結尾：

1. 若 `failsafe`：讀滑鼠位置，落在任一 failsafe point（含 0px 容差，點即觸發）→ `Err(FailSafe)`。
2. `thread::sleep(pause)`。
3. 若 macOS：再睡 `darwin_catch_up`。

`position()` / `size()` / `on_screen()` **不**睡 pause（對齊「讀狀態」），但仍建議做 failsafe 可配置；v1 規定：**只有寫入類與 locate/screenshot 睡 pause**。

控制層（`autogui-control-core`，非 library API）的唯讀讀取：經 `cli::capture_region` 的擷取（`capture`、`display_capture`、指標 proof 的 32×32 驗證、`wait_change`、CLI `capture`）與 CLI／MCP 找圖輪詢的掃描，呼叫期間暫把 `pause` 設為 0、結束後還原（含 panic），fail-safe 檢查照常；送出輸入與改視窗仍睡 pause。上述 library 方法本身的行為不變。

---

## 5. 螢幕與滑鼠

### 5.1 查詢

```rust
impl AutoGui {
    pub fn size(&self) -> Result<Size>;           // 主螢幕
    pub fn position(&self) -> Result<Point>;      // 滑鼠
    pub fn on_screen(&self, x: i32, y: i32) -> Result<bool>;
}
```

### 5.2 Tween

內建與 PyTweening 對齊的 easing，參數 `t ∈ [0, 1]` → `[0, 1]`：

- `linear`
- `ease_in_quad` / `ease_out_quad` / `ease_in_out_quad`
- `ease_in_cubic` / `ease_out_cubic` / `ease_in_out_cubic`
- `ease_in_quart` / `ease_out_quart` / `ease_in_out_quart`
- `ease_in_quint` / `ease_out_quint` / `ease_in_out_quint`
- `ease_in_sine` / `ease_out_sine` / `ease_in_out_sine`
- `ease_in_expo` / `ease_out_expo` / `ease_in_out_expo`
- `ease_in_circ` / `ease_out_circ` / `ease_in_out_circ`
- `ease_in_elastic` / `ease_out_elastic` / `ease_in_out_elastic`
- `ease_in_back` / `ease_out_back` / `ease_in_out_back`
- `ease_in_bounce` / `ease_out_bounce` / `ease_in_out_bounce`

```rust
pub type Tween = fn(f64) -> f64;
```

`move_to` 預設 `linear`。duration=0 或低於 `minimum_duration`：一次跳到終點。  
中間幀：至少每 16ms 送一個絕對座標。macOS drag 禁止 duration=0（強制最少 0.1s）。

### 5.3 移動與拖曳

```rust
impl AutoGui {
    pub fn move_to(&mut self, x: i32, y: i32, duration: Duration, tween: Tween) -> Result<()>;
    pub fn move_rel(&mut self, dx: i32, dy: i32, duration: Duration, tween: Tween) -> Result<()>;
    pub fn drag_to(&mut self, x: i32, y: i32, duration: Duration, tween: Tween, button: MouseButton) -> Result<()>;
    pub fn drag_rel(&mut self, dx: i32, dy: i32, duration: Duration, tween: Tween, button: MouseButton) -> Result<()>;
}
```

便利函式（duration=0、linear、左鍵）必須提供，名稱：

- `move_to_instant(x, y)`
- `click_at(x, y)` 等可放在 `prelude` 或 impl 預設參數風格的 overload。

Rust 沒有預設參數：用額外方法或 builder。規格要求最少這組便利方法：

```rust
pub fn move_to_xy(&mut self, x: i32, y: i32) -> Result<()>; // duration 0
pub fn click(&mut self) -> Result<()>;
pub fn click_xy(&mut self, x: i32, y: i32) -> Result<()>;
pub fn click_button(&mut self, button: MouseButton) -> Result<()>;
pub fn double_click(&mut self) -> Result<()>;
pub fn triple_click(&mut self) -> Result<()>;
pub fn right_click(&mut self) -> Result<()>;
pub fn middle_click(&mut self) -> Result<()>;
```

### 5.4 點擊細節

```rust
pub fn click_ex(
    &mut self,
    x: Option<i32>,
    y: Option<i32>,
    clicks: u32,
    interval: Duration,
    button: MouseButton,
) -> Result<()>;
```

規則：

- `x`/`y` 皆 Some：先 `move_to` 再點。
- 皆 None：在現位置點。
- 只給一個：`InvalidArgument`。
- `clicks` 次，間隔 `interval`。
- 每次 click = down + up。

```rust
pub fn mouse_down(&mut self, button: MouseButton) -> Result<()>;
pub fn mouse_up(&mut self, button: MouseButton) -> Result<()>;
pub fn scroll(&mut self, clicks: i32) -> Result<()>;          // 正=上
pub fn hscroll(&mut self, clicks: i32) -> Result<()>;
pub fn scroll_at(&mut self, clicks: i32, x: i32, y: i32) -> Result<()>;
```

---

## 6. 鍵盤

鍵名對齊 `pyautogui.KEYBOARD_KEYS`（小寫字串）。v1 必支援：

```
a–z, 0–9
enter, return, tab, space, backspace, delete, esc, escape
up, down, left, right
home, end, pageup, pagedown
shift, shiftright, ctrl, ctrlright, alt, altright, cmd / win / meta
capslock, numlock, scrolllock
f1–f24
printscreen, insert, pause, sleep
volumedown, volumeup, volumemute
```

`cmd`、`win`、`meta`、`command` 視為同一修飾鍵（依 OS 對應 Super/Win/Command）。

```rust
impl AutoGui {
    pub fn write(&mut self, text: &str, interval: Duration) -> Result<()>;
    pub fn press(&mut self, key: &str) -> Result<()>;
    pub fn press_times(&mut self, key: &str, presses: u32, interval: Duration) -> Result<()>;
    pub fn key_down(&mut self, key: &str) -> Result<()>;
    pub fn key_up(&mut self, key: &str) -> Result<()>;
    pub fn hotkey(&mut self, keys: &[&str]) -> Result<()>;
    pub fn hold(&mut self, keys: &[&str]) -> Result<KeyHold<'_>>;
}

pub struct KeyHold<'a> { /* Drop 時 key_up 全部 */ }
```

規則：

- `write`：可印字元走文字輸入（處理 Unicode，不要拆成美式鍵盤掃描碼亂打）。`\n` = Enter，`\t` = Tab。
- `hotkey(['ctrl','c'])`：依序 down，反序 up。
- 未知鍵名：`InvalidArgument`。
- `hold` 用 RAII，panic 也要盡力釋放（Drop）。

---

## 7. 截圖與找圖

### 7.1 截圖

```rust
pub struct Screenshot {
    pub width: u32,
    pub height: u32,
    // RGB8 像素，row-major
}

impl AutoGui {
    pub fn screenshot(&mut self) -> Result<Screenshot>;
    pub fn screenshot_region(&mut self, region: Box) -> Result<Screenshot>;
    pub fn screenshot_to_file<P: AsRef<Path>>(&mut self, path: P) -> Result<Screenshot>;
    pub fn pixel(&mut self, x: i32, y: i32) -> Result<Rgb>;
    pub fn pixel_matches_color(&mut self, x: i32, y: i32, color: Rgb, tolerance: u8) -> Result<bool>;
}
```

`pixel_matches_color`：每個通道 `|a-b| <= tolerance`。

`Screenshot` 必須能：

- `save(path)`
- `get_pixel(x, y) -> Rgb`
- 轉成找圖 haystack

### 7.2 找圖參數

```rust
pub struct LocateOptions {
    pub grayscale: bool,          // 預設 false
    pub confidence: Option<f32>,  // 0.0–1.0；None = 精確匹配
    pub region: Option<Box>,
    pub min_search_time: Duration, // 預設 0；>0 時重試直到超時或找到
}

impl Default for LocateOptions { /* ... */ }
```

```rust
impl AutoGui {
    pub fn locate(&self, needle: &Screenshot, haystack: &Screenshot, opt: &LocateOptions) -> Result<Box>;
    pub fn locate_all(&self, needle: &Screenshot, haystack: &Screenshot, opt: &LocateOptions) -> Result<Vec<Box>>;
    pub fn locate_on_screen<P: AsRef<Path>>(&mut self, image: P, opt: &LocateOptions) -> Result<Box>;
    pub fn locate_all_on_screen<P: AsRef<Path>>(&mut self, image: P, opt: &LocateOptions) -> Result<Vec<Box>>;
    pub fn locate_center_on_screen<P: AsRef<Path>>(&mut self, image: P, opt: &LocateOptions) -> Result<Point>;
    pub fn click_image<P: AsRef<Path>>(&mut self, image: P, opt: &LocateOptions) -> Result<Point>;
}
```

也要接受已載入的 `Screenshot` 當 needle，避免只能吃檔案。

行為：

- 精確模式（`confidence is None`）：逐像素 RGB 全等（grayscale 時比亮度）。
- `confidence is Some`：需 `opencv` feature，使用標準化互相關或 template match；分數 < confidence → 當沒找到。
- `locate_all` 必須抑制重疊（預設：重疊 IoU > 0.3 的重複框丟掉，留分數高者；精確模式留先掃到的）。
- `click_image`：`locate_center_on_screen` + `click_xy`。
- region 超出螢幕：裁切到交集；交集為空 → `InvalidArgument`。
- needle 大於 haystack → `InvalidArgument`。

效能目標（非硬門檻，寫進 README）：

- 1920×1080 截圖 < 200ms
- 精確 locate 小模板（≤80×40）於 1920×1080 < 2s

---

### 7.3 畫面差異（0.3.0）

`Screenshot::diff` 與 MCP `wait_change`，見 §21。

## 8. Windows 視窗控制

### 8.1 查詢函式

```rust
impl AutoGui {
    pub fn get_all_windows(&self) -> Result<Vec<Window>>;
    pub fn get_all_titles(&self) -> Result<Vec<String>>;
    pub fn get_active_window(&self) -> Result<Option<Window>>;
    pub fn get_windows_with_title(&self, title: &str) -> Result<Vec<Window>>;
    pub fn get_windows_at(&self, x: i32, y: i32) -> Result<Vec<Window>>;
}
```

規則：

- 只回 **可見** 視窗（`IsWindowVisible` 且面積 > 0，排除 tool window 可選，v1：可見且有標題或有面積都列入；`get_all_titles` 可含空字串，與 PyGetWindow 相同）。
- `get_windows_with_title`：**子字串、大小寫敏感**（對齊 PyGetWindow `title in titlebar`）。另提供：

```rust
pub fn get_windows_with_title_ci(&self, title: &str) -> Result<Vec<Window>>; // 大小寫不敏感，額外 API
```

- `get_windows_at`：視窗矩形含該點（含邊）。
- 非 Windows：全部回 `Err(UnsupportedPlatform)`。
- `Window` 可 clone；內部持有 `HWND`（`isize`）。視窗已銷毀後的方法回 `WindowNotFound`。

### 8.2 Window

```rust
pub struct Window { /* HWND + 快取標題可失效 */ }

impl Window {
    pub fn title(&self) -> Result<String>;
    pub fn hwnd(&self) -> isize;

    pub fn left(&self) -> Result<i32>;
    pub fn top(&self) -> Result<i32>;
    pub fn right(&self) -> Result<i32>;
    pub fn bottom(&self) -> Result<i32>;
    pub fn width(&self) -> Result<i32>;
    pub fn height(&self) -> Result<i32>;
    pub fn size(&self) -> Result<Size>;
    pub fn box_rect(&self) -> Result<Box>;
    pub fn topleft(&self) -> Result<Point>;
    pub fn center(&self) -> Result<Point>;
    pub fn area(&self) -> Result<i64>;

    pub fn is_minimized(&self) -> Result<bool>;
    pub fn is_maximized(&self) -> Result<bool>;
    pub fn is_active(&self) -> Result<bool>;

    pub fn activate(&self) -> Result<()>;
    pub fn maximize(&self) -> Result<()>;
    pub fn minimize(&self) -> Result<()>;
    pub fn restore(&self) -> Result<()>;
    pub fn close(&self) -> Result<()>; // WM_CLOSE，可能被對話框擋住
    pub fn hide(&self) -> Result<()>;
    pub fn show(&self) -> Result<()>;

    pub fn move_to(&self, left: i32, top: i32) -> Result<()>;
    pub fn move_rel(&self, dx: i32, dy: i32) -> Result<()>;
    pub fn resize_to(&self, width: i32, height: i32) -> Result<()>;
    pub fn resize_rel(&self, dw: i32, dh: i32) -> Result<()>;
}
```

幾何一律用 `GetWindowRect` 的螢幕座標（含邊框）。  
`activate` 失敗（被前景鎖定）必須回 `PermissionDenied("SetForegroundWindow")`，禁止靜默失敗。  
`resize_to` / `move_to` 對最大化視窗：先 `restore` 再改位置，或文件註明「最大化時 SetWindowPos 可能被忽略」——規格選定：**先 restore 再套用**，行為可預測。

視窗方法也要跑 pause（改狀態算寫入）。fail-safe 在呼叫當下檢查滑鼠。

---

## 9. 目錄結構

```text
autogui-rs/
  AGENTS.md
  SPEC.md
  README.md
  CHANGELOG.md
  Cargo.toml
  src/
    lib.rs              // 重匯出公開 API
    error.rs
    types.rs
    settings.rs
    tween.rs
    failsafe.rs
    gui.rs              // AutoGui
    mouse.rs
    keyboard.rs
    keys.rs             // 鍵名表
    screen.rs           // size/position/screenshot/pixel
    locate.rs
    window.rs           // 跨平台 stub
    window_win.rs       // cfg(windows)
    uia.rs              // §18 型別、純邏輯、非 Windows stub
    uia_win.rs          // cfg(all(windows, feature = "uia"))
    diff.rs             // §7.3 畫面差異
    stop.rs             // §19 緊急停止
    clipboard.rs        // §20 跨平台介面
    clipboard_win.rs    // cfg(windows)
  examples/
    cheat_sheet.rs
    spiral_drag.rs
  tests/
    tween_failsafe.rs
    locate_synthetic.rs // 用生成圖，不碰真實螢幕
    keys.rs
```

`lib.rs` 保持薄。禁止把 Win32 呼叫塞進 `gui.rs`。

---

## 10. 測試規格

### 10.1 必須有的單元測試（不碰真實 GUI）

| 測試 | 斷言 |
|---|---|
| tween 邊界 | f(0)=0, f(1)=1（elastic/back/bounce 允許短暫越界，但 0/1 端點固定） |
| center(Box) | 偶數寬高無條件捨去與 Py 一致（整數除法） |
| failsafe 幾何 | 四角點命中、離角 1px 不命中 |
| pixel tolerance | (10,10,10) vs (12,8,10) tolerance 2 → true；1 → false |
| locate 合成圖 | 紅底 200×200 中放 10×10 藍塊，locate 回正確 Box |
| locate 找不到 | ImageNotFound |
| locate_all 兩個不相鄰塊 | 長度 2 |
| 鍵名表 | enter/esc/cmd/win 可解析 |
| 熱鍵順序 | 用 mock backend 記錄 down/up 順序為 ctrl down, c down, c up, ctrl up |

### 10.2 Mock 後端

`AutoGui` 內部 trait：

```rust
pub(crate) trait Backend {
    fn mouse_pos(&self) -> Result<Point>;
    fn move_mouse(&mut self, p: Point) -> Result<()>;
    fn button(&mut self, b: MouseButton, down: bool) -> Result<()>;
    fn scroll(&mut self, dy: i32, dx: i32) -> Result<()>;
    fn key(&mut self, key: &str, down: bool) -> Result<()>;
    fn text(&mut self, s: &str) -> Result<()>;
    fn screen_size(&self) -> Result<Size>;
    fn capture(&self, region: Option<Box>) -> Result<Screenshot>;
}
```

單元測試注入 `FakeBackend`。正式 `new()` 用 OS backend。

### 10.3 Live 測試（`#[ignore]`）

- 移動滑鼠到 (50,50) 再讀 position，容差 2px（DPI/加速可能造成偏差；若 OS 加速干擾，測試文件註明並用相對移動）。
- Windows only：開 `notepad.exe`，`get_windows_with_title("Untitled")` 或當地語系標題，`resize_to(640,480)`，讀 size 容差 20px（邊框）。測完 `close()`。

環境變數：`AUTOGUI_LIVE=1`。

---

## 11. 安全與權限

- README 必須用粗體寫：預設 fail-safe 開啟；測試時把滑鼠甩到角落可中止。
- 範例禁止 `failsafe = false`，除非範例檔名含 `unsafe`。
- macOS README：要開輔助使用權限。
- Linux README：X11 通常可動；Wayland 可能要 uinput 群組或失敗。
- Windows README：部分全螢幕遊戲/系統視窗 `SetForegroundWindow` 會失敗。
- 本庫可用於 RPA / 測試；文件不得教導規避防作弊或未授權操作他人電腦。

---

## 12. README 最低內容

1. 安裝：`autogui = "0.1"`
2. 20 行 cheat sheet（對應 SPEC 成功標準）
3. Features 表
4. 平台限制（視窗僅 Windows）
5. Fail-safe
6. Live test 指令
7. 與 PyAutoGUI 差異表（見 §13）

---

## 13. 與 PyAutoGUI 的刻意差異

| PyAutoGUI | autogui-rs |
|---|---|
| 模組級全域 `PAUSE`/`FAILSAFE` | `AutoGui.settings` |
| 預設參數很多 | 便利方法 + `*_ex` / `LocateOptions` |
| locate 可回 None（舊版） | 預設 `ImageNotFound` |
| PIL.Image | `Screenshot` |
| 視窗屬性可直接賦值 `win.width = 100` | 只用 `resize_to` / `move_to` |
| `typewrite` | `write`（保留 `typewrite` 為 `write` 的 deprecated alias 函式） |
| 訊息框 | 不做 |
| 僅主螢幕 | 相同 |

允許 `pub fn typewrite(...)` 轉呼叫 `write`。

---

## 14. 里程碑（Grok Build 必須按序）

**M0 — 骨架（0.5h）**  
workspace、空模組、`cargo test` 綠、FakeBackend trait。

**M1 — 純邏輯**  
types / tween / failsafe / Settings。測試齊。

**M2 — 輸入**  
mouse + keyboard + keys，FakeBackend 測試熱鍵順序與 click_ex。接 enigo。

**M3 — 螢幕**  
size/position/screenshot/pixel。合成測試 + 真實截圖 smoke（ignore）。

**M4 — 找圖**  
精確匹配必做。`opencv` feature 可先 stub 成 FeatureDisabled，但 API 要在。合成圖測試必過。

**M5 — Windows 視窗**  
完整 Win32。非 Windows stub。Notepad live 測試寫好但 ignore。

**M6 — 文件**  
README、examples/cheat_sheet.rs、CHANGELOG、clipp/fmt 綠。

**M7 — UI Automation（0.3.0）**  
§18。選擇器純邏輯測試、非 Windows / feature 關閉的錯誤型別測試、Notepad live 測試（ignore）。

**M8 — 等待、批次、緊急停止（0.3.0）**  
§7.3、§19、§21。

**M9 — 路徑拖曳、剪貼簿（0.3.0）**  
§5.3 `drag_path`、§20。

每個里程碑結束時提交訊息格式：

```
feat(mN): <one line>
```

---

## 15. 公開 prelude

```rust
pub use crate::{
    AutoGui, Settings, Error, Result,
    Point, Size, Box, Rgb, MouseButton,
    LocateOptions, Window, Tween,
    center,
};
```

`Box` 與 `std::boxed::Box` 衝突：公開型別名 **`Rect`** 當主名稱，`Box` 作為 `pub type Box = Rect` 保留，README 主推 `Rect`。

修正：程式裡用 `Rect`，Py 對齊別名 `pub type Box = Rect`。

---

## 16. Grok Build 驗收清單（agent 自勾）

- [ ] `cargo test` 非 ignored 全過
- [ ] `cargo clippy --all-targets -- -D warnings` 過
- [ ] 無 `unwrap`/`expect` 在 `src/` library 路徑（測試可）
- [ ] 視窗 API 在 Linux 編譯成功
- [ ] `locate_on_screen` / `get_windows_with_title` 出現在 README
- [ ] examples 可 `cargo run --example cheat_sheet`（failsafe 開；範例只印 size/position，不亂移滑鼠，或移完移回）
- [ ] `cheat_sheet` 範例預設 **不要**自動拖曳；spiral_drag 單獨 example 並在檔首註解警告

---

## 17. 給 Grok Build 的實作備註

- 先寫 FakeBackend 與測試，再接 enigo，避免沒有實體顯示器時無法開發。
- HWND 用 `windows::Win32::Foundation::HWND`，對外 `isize`。
- 列舉視窗時跳過不可見與 `WS_EX_TOOLWINDOW` 可作為過濾；v1 預設：**可見即可**，與 PyGetWindow 接近即可，不追求像素級清單一致。
- DPI Awareness：Windows 宣告 `PerMonitorV2`（在 README 說明呼叫端 exe 的 DPI 意識會影響座標）。Library 不強行改 process DPI，但 example 可呼叫 `SetProcessDpiAwarenessContext`。
- 找圖精確模式可用簡單雙迴圈；影像大時可先做 2× 降採樣粗搜再精修，但結果必須與全像素搜尋一致。
- 禁止在 library 裡 `println!`。
- 禁止新增 network dependency。

---

## 18. UI Automation（0.3.0，Windows only）

- 檔案：`src/uia.rs`（型別、選擇器純邏輯、非 Windows stub）、`src/uia_win.rs`（`cfg(all(windows, feature = "uia"))`）。
- 非 Windows 回 `UnsupportedPlatform`；feature `uia` 關閉回 `FeatureDisabled("uia")`。
- COM 只在 `UiAutomation` 擁有的單一 MTA worker thread 初始化；跨執行緒只傳純資料。呼叫端以逾時等待，worker 卡住時放棄並重建，永不 join 卡住的 thread。
- 以廣度優先逐層走訪並受 `max_nodes` / `max_depth` 限制，禁止 `FindAll(TreeScope_Subtree)`。
- `IsPassword` 元素的值永不回傳。樹狀文字是不可信資料。

```rust
pub struct UiSnapshotOptions { pub query: Option<String>, pub role: Option<String>, pub max_nodes: usize, pub max_depth: usize } // 預設 150 / 12
pub struct UiNode { pub index: usize, pub depth: usize, pub role: String, pub name: String, pub automation_id: String,
                    pub rect: Rect, pub enabled: bool, pub focused: bool, pub offscreen: bool,
                    pub patterns: Vec<String>, pub value: Option<String>, pub runtime_id: Vec<i32> }
pub struct UiSnapshot { pub nodes: Vec<UiNode>, pub truncated: bool } // fn to_text(&self) -> String
pub enum NameMatch { Exact, Contains }                                  // 不分大小寫
pub struct UiSelector { pub index: Option<usize>, pub name: Option<String>, pub name_match: NameMatch,
                        pub role: Option<String>, pub automation_id: Option<String>,
                        pub runtime_id: Option<Vec<i32>> }             // 元素參照釘選 RuntimeId
pub enum UiAction { Invoke, Toggle, Select, Expand, Collapse, Focus }

impl UiAutomation {
    pub fn new() -> Result<Self>;
    pub fn snapshot(&mut self, window: &Window, options: &UiSnapshotOptions) -> Result<UiSnapshot>;
    pub fn resolve(&mut self, window: &Window, selector: &UiSelector) -> Result<UiNode>;
    pub fn act(&mut self, window: &Window, selector: &UiSelector, action: UiAction) -> Result<UiNode>;
    pub fn set_value(&mut self, window: &Window, selector: &UiSelector, text: &str) -> Result<String>; // 回讀值
    // snapshot_within / resolve_within / act_within / set_value_within：同上，另加 `timeout: Duration`
    // 與 `check: &dyn Fn() -> Result<()>`（取消、緊急停止）。動作開始前逾時或 check 失敗 → 動作絕不執行；
    // 動作開始後逾時 → `Error::Uia("unconfirmed: …")`，呼叫端須重新觀察，不可盲目重試。
}
```

- 密碼判定失敗（`IsPassword` 讀取錯誤）視同密碼。
- `ui_click` 的實體點擊後援：點位裁切至主螢幕，且 `WindowFromPoint` → `GA_ROOT` 必須等於目標視窗，否則拒絕（被其他視窗覆蓋）。

選擇器：無符合 → `ElementNotFound`；多於一個 → `AmbiguousElement(n)`。

MCP：`ui_snapshot`（唯讀）、`ui_click`、`ui_set_value`、`ui_wait`（唯讀，`state` = `present|absent`，`abort_on`）。元素參照為 `e{gen}-{index}`；新 snapshot 或 `windows_list` 使舊參照失效。CLI：`ui snapshot|click|set-value|wait`。

## 19. 緊急停止

- `Settings::stop_key: bool`，預設 `true`。`AutoGui::before_action` 在 `stop_key && stop::chord_down()` 時回 `Error::Stopped`。
- `src/stop.rs`：`pub fn chord_down() -> bool`（非 Windows 恆為 false）；`pub struct StopLatch`（`arm()`、`tripped()`、`check() -> Result<()>`），30 ms 輪詢 thread 設定 `AtomicBool`。
- MCP server 對整個連線閂鎖：觸發後所有會改變狀態的工具回 `stopped` 直到重啟；唯讀工具照常。任何工具回傳 `Error::Stopped`（例如 `before_action` 比輪詢先看到組合鍵）也會觸發閂鎖並隱藏提示視窗。
- `hotkey` 拒絕任何包含 ctrl+alt+f12 的組合鍵（避免注入的按鍵觸發自己）。
- 緊急停止**補充**角落 fail-safe，從不取代它。

## 20. 剪貼簿貼上

- `src/clipboard.rs` / `src/clipboard_win.rs`：`pub fn get_text() -> Result<Option<String>>`、`pub fn set_text(text: &str) -> Result<()>`。
- `AutoGui::paste(&mut self, text: &str, restore: bool) -> Result<bool>`：設定文字、送 Ctrl+V、等待 150 ms 後還原；回傳是否已還原。
- 只還原文字；原剪貼簿非文字時不還原，結果會說明。送 Ctrl+V 前重新確認前景視窗。
- Windows 寫入時同時放入註冊格式 `ExcludeClipboardContentFromMonitorProcessing`（任意資料）、`CanIncludeInClipboardHistory`（DWORD 0）、`CanUploadToCloudClipboard`（DWORD 0），讓文字不進剪貼簿歷程記錄與雲端剪貼簿（還原的舊文字亦同）；任一格式設定失敗則整個寫入失敗。
- MCP：`paste_text`；CLI：`paste <title> <text>`。

## 21. Agent 工具：等待與批次

- `wait_change`（§7.3）：以 `Screenshot::diff(&self, other, tolerance) -> Result<FrameDiff>`（`FrameDiff { ratio: f64, bounds: Option<Rect> }`，尺寸不同 → `InvalidArgument`）輪詢視窗或顯示器直到變化比例超過門檻或逾時。
- `drag_path`（§5.3）：`AutoGui::drag_path(&mut self, points: &[Point], duration: Duration, button: MouseButton) -> Result<()>`，2..=256 點，依線段長度分配時間，所有路徑都會放開按鍵。
- `run`：1..8 個 `{tool, arguments}` 步驟，依序經 `Session::call` 執行（proof、fail-safe、取消檢查不變），第一個錯誤即停止。禁止巢狀 `run`、`app_launch`、`screensaver`。`capture_id` 寫 `"$last"` 代表批次中最新一次 capture。
- `capture` 的 Set-of-Mark 與影像格式（`crates/control/src/mcp/marks.rs`）：`capture`／`display_capture` 接受 `format`（`png` 預設｜`jpeg`）與 `quality`（1..=100，預設 75，僅 jpeg；未給 `format:"jpeg"` 卻給 `quality` → `invalid_argument`）；輸出加 `format`，圖片 MIME 對應 `image/png`／`image/jpeg`，12 MiB 上限不變。僅 `capture` 接受 `marks:true`：以 `UiAutomation::snapshot_within`（500 節點、深度 20）取得 UIA 樹，選出 enabled、非 offscreen、具 invoke/toggle/select/expand_collapse/value 其一或屬可操作 role 的元素，裁到擷取區域，邊長須 ≥ 8 px 且縮圖後 ≥ 2 px，相同矩形只留第一個，依 (top, left) 排序、最多 255（超過 → `marks_truncated:true`）。只在**回傳影像**上畫編號方框（內建 5×7 數字字型，無新依賴）；`CaptureProof.frame` 保持原圖。輸出 `marks[]` = `{mark, element(e<gen>-<index>), role, name(≤80 字元，不可信), x, y(影像座標，可直接給 click_at), rect(桌面像素)}`。標記擷取像 `ui_snapshot` 一樣開新的 ref generation，使舊 ref 失效。UIA 逾時／失敗 → 整個呼叫失敗且不存 proof。伺服器不開網路埠；`capture` 本身不呼叫模型。使用者另行設定的視覺委派模型見 §23。
- `capture` 的可見性（`crates/control/src/cover.rs`）：擷取區域為視窗**可見框架**（`DWMWA_EXTENDED_FRAME_BOUNDS`；取不到、為空或不在 `GetWindowRect` 內時退回 `GetWindowRect`）與所選顯示器（預設主螢幕）的交集，proof 的 bounds／region 與幾何比對同此；`Window::box_rect` 的其他呼叫端仍用 `GetWindowRect`。擷取前、後各做兩道檢查，任一不過 → `permission_denied`、不可重試（`another window covers the target window…`），不回傳影像、不存 proof：
  1. **z-order（主規則）**：從目標以 `GetWindow(GW_HWNDPREV)` 走到最上層（上限 4096 個視窗；超過上限，或視窗變動造成走訪沒有結束，一律拒絕）。在目標前方的視窗，只要可見、未最小化、未 cloaked、`GetWindowDisplayAffinity` 不是 `WDA_EXCLUDEFROMCAPTURE`（AutoGui 自己的操作提示與動作標記因此豁免），且 DWM 框架（取不到時用 `GetWindowRect`，physical pixels）與擷取區域重疊至少 4×4 px，就算覆蓋。重疊寬或高不到 4 px 的細條（例如自動隱藏工作列沿最大化視窗留下的 2 px）不算，這只適用擷取；輸入點只要重疊 1 px 就算。目標自己的視窗不算覆蓋：`GW_OWNER` 鏈上有目標的視窗（最多走 64 層），以及目標 UI thread 上已知類別的暫時性無 owner 視窗：選單（`#32768`）、原生下拉清單（`ComboLBox`，它的 owner 是桌面）與 tooltip（`tooltips_class32`）。同 thread 的其他無 owner 頂層視窗都算覆蓋，包括無框 `WS_POPUP` 視窗，例如 Qt、WPF、WinForms 或 Electron 應用程式的第二個聊天或帳號視窗；同 process 其他 thread 的視窗也算覆蓋。同 thread 的 `#32768` 選單即使來自同 thread 的另一個視窗，仍視為目標自己的視窗而放行；這是已知的放寬。Layered 視窗（`WS_EX_LAYERED`，不論是否 click-through）：有 `LWA_ALPHA` 時，alpha 為 0 才不算；只有 color key 時算覆蓋；沒有 layered 屬性（`UpdateLayeredWindow` 的逐像素 alpha，無法得知）時一律算覆蓋（fail closed），只豁免系統陰影類別 `SysShadow` 與目標 thread 自己的視窗。
  2. **命中測試（第二道）**：區域內 7×7 取樣點（距邊 24 px，短邊點數較少）做 `WindowFromPoint` → `GA_ROOT`。命中的頂層視窗必須是目標，或依上述規則屬於目標；查不到視窗也算覆蓋。命中測試本身會跳過隱藏、cloaked 與 click-through 視窗。擷取時，命中 `WDA_EXCLUDEFROMCAPTURE` 視窗不算覆蓋，因為它不會出現在影像中，其後方實際可見的內容已由 z-order 規則判斷；輸入時則算覆蓋。

  檢查成本（release，本機 28 個可見頂層視窗）：一次擷取檢查（z-order 加 49 點命中測試）約 1.5 ms，擷取前後共兩次；從目標開始的 z-order 走訪約 0.007 ms，走完整個桌面約 0.17 ms。`vision_ask` 經 `capture` 擷取，同受此限。CLI `capture <window> <file>` 用同一個可見框架與同一套檢查，被覆蓋時 exit 5（BLOCKED）。`display_capture` 是刻意的整個畫面擷取，不做此檢查。輸入點用同一套規則（重疊 1 px 即算），被覆蓋 → `permission_denied`、不可重試：視窗 proof 的指標工具（`click_at`、`pointer_move`、`drag`、`drag_path`、`scroll`）在每次 proof 驗證時檢查輸入點，含送出前的最後一次驗證；`drag_path` 在送出前的最後一次驗證時檢查**每個**路徑點，不只起點與終點（`another window covers the input point…`）。`click_image` 與 CLI `click` 只在可見框架內辨識影像，並在點擊當下檢查點擊點（`another window covers the image's click point…`）。MCP 錯誤提示：`a window in front of the target would be captured or clicked instead; ask the user to move or minimize it, or use display_capture only if a whole-screen capture is intended`。

## 22. 操作提示視窗與動作紀錄（autogui-control-core，非 library API）

- 設定：`%LOCALAPPDATA%\AutoGui\settings.json` = `{"overlay": bool, "action_log": bool}`，預設皆 `true`；檔案缺少或損毀 → 預設值。環境變數 `AUTOGUI_OVERLAY`、`AUTOGUI_ACTION_LOG`（`0/1`、`off/on`、`false/true`）覆寫。CLI `settings [overlay on|off] [action-log on|off]`。MCP 每次工具呼叫重新讀取；沒有任何 MCP 工具能變更它。單元測試（`cfg(test)`）一律視為關閉。
- 提示視窗（`crates/control/src/overlay.rs`，僅 Windows）：每個 process 一條 UI thread 擁有視窗；`WS_POPUP` + `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`，`HTTRANSPARENT`、`MA_NOACTIVATE`，藍底白字、alpha 112，`WDA_EXCLUDEFROMCAPTURE`（設定失敗則不顯示提示）。內容：「Computer use! Don't move!」與停止組合鍵（依 `AUTOGUI_LANG`，否則 Windows 介面語言）。`Session::call` 在未觸發緊急停止時 `touch()`；最後一次呼叫 15 秒後隱藏；偵測到 Ctrl+Alt+F12、停止或 `Session` 結束時 `hide()`。註冊 target（`windows_list` 等）時排除此視窗。
- 動作標記（`crates/control/src/marker.rs` 純邏輯、`overlay.rs` 第二個視窗 `AutoGuiActionMarker`，同一條 UI thread，僅 Windows）：與提示視窗相同的 `WS_POPUP` + `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`、`HTTRANSPARENT`、`MA_NOACTIVATE`，色鍵透明 + alpha 230，`WDA_EXCLUDEFROMCAPTURE` 為必要條件（設定失敗則不建立標記視窗）。內容：輸入點的紅色圓環（96 DPI 時直徑 44 px）與英文短標籤（`click`、`double-click`、`right-click`、`scroll up 3`、`move`、`drag`、`click image`、`set value`、UIA 方法名），拖曳加折線（最多 64 點），UIA 動作加元素外框；標籤**不含**輸入文字。指標工具與 `click_image` 在**提交時**顯示：所有 proof 驗證與游標檢查通過後、第一個輸入事件之前，不加延遲，也不影響 32×32 像素驗證或覆蓋檢查；UIA pattern 動作與 `ui_set_value` 於成功後、`ui_click` 實體點擊於點擊後標示（離屏或空矩形元素不加外框／不標示）。停留 1200 ms，拖曳為拖曳時間 + 1200 ms（上限 12 s）。`type_text`、`paste_text`、`hotkey`、`window_control` 不標示。跟隨同一個 `overlay` 設定，緊急停止觸發後不再顯示；`hide()`、Ctrl+Alt+F12 立即移除；`windows_list` 排除此視窗。取捨：因排除於擷取，OBS／RDP 錄影也看不到標記。
- 動作紀錄（`crates/control/src/action_log.rs`）：`%LOCALAPPDATA%\AutoGui\logs\actions-YYYY-MM-DD.jsonl`（本機日期），每行以 `ts`、`pid` 開頭，其餘欄位 `source`（`mcp`/`cli`）、`tool` 或 `command`、`window`?、`args`、`in_run`?、`ms`、`ok`、`code`?、`error`?，以 append 模式單次寫入。`type_text`／`paste_text`／`ui_set_value` 的 `text`（含 `run` 步驟內）與 CLI `type`／`paste`／`ui set-value` 的文字改為 `"[N chars]"`；未知工具、文字工具與格式錯誤的 `run`（`steps` 非陣列、步驟格式錯誤或 `run` 帶多餘鍵）採允許清單：只有選擇器鍵（`target`、`element`、`name`、`name_match`、`role`、`automation_id`）保留，其餘字串一律 `"[N chars]"`；`app_launch.args` 記為 `"[N args]"`；`args` 序列化超過 8 KB 改記 `{"truncated_bytes": N}`；未知 CLI 命令只記命令名與參數個數；`settings` 變更在生效前記錄 before/after。其他字串截斷 300 字元。超過 30 天的檔案在每個 process 第一次寫入時刪除。寫入失敗不影響工具結果。

## 23. 自動選擇視窗與視覺委派模型（autogui-control-core，非 library API）

### 23.1 `window_find`

- 輸入 `{app?, title?, hint?, activate?=true, search_tabs?=true, select_tab?=true, ask_model?=false, profile?, effort?}`，至少要有 `app`、`title`、`hint` 其一；`profile`／`effort` 只能搭配 `ask_model:true`。
- `app`：友善名稱對應執行檔（`crates/control/src/window_pick.rs` 的 `ALIASES`，如 chrome→`chrome`、edge→`msedge`、browser→所有瀏覽器、blender→`blender`、vscode→`code`、godot→`godot*` 前綴），其餘視為執行檔基本名稱；沒有任何視窗的 process 符合時改當標題子字串。`title` 為必要的標題子字串（不分大小寫）。只考慮有標題、非操作提示視窗，依 z-order 最多 64 個。
- 評分（純函式 `window_pick::rank`，單元測試涵蓋）：hint 完整出現在標題 +100、部分字詞最多 +60（只計有區別性的字詞：副檔名如 `txt`、`json` 與標題常見字如 `chrome`、`notepad`／`記事本` 不給部分分數；只由這些字組成的 hint 只能整段比對）；分頁名稱符合時 ×0.8 計分並記錄分頁；前景 +15；z-order 排名 +10/+8/+6…；最大 +5（一律以 `GetWindowPlacement` 還原尺寸比較，最小化與可見視窗同一基準；讀不到時用視窗矩形）；最小化 −5；有 owner −10；`WS_EX_TOOLWINDOW` −40；DWM cloaked −30；未最小化且可見視窗矩形 < 200×120 −40；屬於執行本伺服器的 process 鏈（`window_pick::host_chain`：本 process 往上的父 process，即 Agent CLI、shell、終端機；遇 `explorer` 等系統殼層、已結束的父 process 或比子 process 晚建立的 pid（重用）即停止）的視窗不加前景分並 −40，因此排在同等 hint 分數的其他一般視窗（非工具、非 cloaked、非極小）之後。平手規則：與最高分差距 ≤ 5 且 hint 分數與最高分者相同的候選有兩個以上 → `ambiguous:true`，其中 z-order 最前者（最近使用）勝出（`window_pick::break_ties`，最大視窗等小額加分不能在差距內蓋過最近使用；hint 分數較低者不進平手組，因此不符合 hint 的前景視窗不會靠平手蓋過唯一符合的視窗），`decided_by` 為 `z-order (most recently used)`，除非 `ask_model` 由視覺委派模型依文字清單（標題、process、分頁名稱；不傳截圖）選擇（`model`）；否則為 `score`。只有 hint 時，結果必須符合 hint（不符合者先移除再套用平手規則）。
- 只有在沒有任何標題完整含 hint 時，才以 UI Automation（role `TabItem`，每視窗 3 秒、最多 6 個瀏覽器或 Windows 11 記事本視窗）讀分頁名稱；Chrome 滑鼠停留時附加的 ` - <記憶體標籤> - <大小>`（如 ` - 記憶體用量 - 16.7 MB`、` - Memory usage - 16.7 MB`；標籤須含 memory／記憶體／内存／メモリ／메모리，大小須為數字加 B/K/M/G/KB/MB/GB 等單位，因此 `Downloads - ubuntu.iso - 4 GB` 這類標題不變）在比對與回報前移除；讀取失敗只加 `notes`。`notes` 只在確實讀過分頁時才說「標題或分頁名稱都不含」。
- `wait`（0–30 秒，預設 0）：每 150 ms 重新列舉，直到有符合的視窗。`app` 為 `ALIASES` 內的已知名稱時只依執行檔比對；未知名稱在 `wait` 用完後才退回標題子字串（`blender.exe` 是主控台程式，啟動時會先出現標題為其路徑的終端機視窗）。
- 有 hint 但選出的視窗不符合 hint（`hint_matched:false`，`app`／`title` 搜尋時）→ 仍回傳候選，但**不**切換視窗也不選分頁（`activated:false`，`notes` 說明）；沒有 hint 或符合時才依 `activate` 切換。`activate` 時呼叫 `Window::activate` 並確認前景，`PermissionDenied`（SetForegroundWindow／失去前景）時每 150 ms 重試，最多 3 秒；符合的背景分頁以 SelectionItemPattern（失敗改 InvokePattern）選取，不移動滑鼠；先試清理後的名稱，再試 UIA 原始名稱；緊急停止與取消直接結束呼叫，其他失敗只加 `notes`。選取分頁後最多等 1 秒讓視窗標題更新，再回報 `window.title` 與第一個候選的標題。`ask_model:true` 不可在 `run` 內使用。
- `dismiss_startup`（預設 true，只在實際切換視窗時）：選中視窗的執行檔在 `window_pick::STARTUP_SCREENS`（目前 blender→Escape）、process 啟動未滿 120 秒、且此連線尚未對該 pid 處理過時，等到 process 滿 4 秒（啟動畫面已繪製），確認前景後送出關閉按鍵一次，輸出 `startup_dismissed {keys, process_age_ms}`；否則為 null。
- 依排名重新註冊 target（最多 10 個；`target` 為選擇結果，舊 target 失效）。輸出 `target, window, score, reasons, ambiguous, decided_by, model, hint_matched, tab, startup_dismissed, activated, candidates[], notes[]`（`hint_matched`：沒有 hint 時為 `null`）。沒有符合 → `not_found`；只有在允許啟動程式（`AUTOGUI_ALLOW_LAUNCH=1`）時訊息才建議 `app_launch`。

### 23.2 視覺委派（`vision_ask`、`autogui-control vision`）

- 設定：`settings.json` 的 `vision` = `{default?, profiles: {名稱: {command[], model_args[], effort_args[], image_args[], model?, effort?, timeout?, description?}}}`；profile 內未知鍵為錯誤，`vision` 區段的其他鍵原樣保留（preset／default／remove 改寫時不刪），疑似拼錯（與 `default`／`profiles` 編輯距離 ≤ 2）或放錯層的 profile 鍵由 `vision list` 警告。`command` 直接執行（不經 shell，PATH 依 `.exe/.com/.cmd/.bat` 解析）；佔位符 `{model} {effort} {image} {dir} {output} {prompt} {prompt_file}`（`{prompt_file}` 為工作目錄中的 UTF-8 提示檔）；元素恰為 `{model_args}`／`{effort_args}`／`{image_args}` 時，值存在才展開對應清單；`{prompt}` 與 `{prompt_file}` 都沒有時提示經 stdin。解析出的程式是 `.cmd`／`.bat`（cmd.exe 不能接收含換行的參數、整行上限 8191 字元）時，`{prompt}` 改為一行說明（指向 stdin 與提示檔），完整提示經 stdin。有 `{output}` 時優先讀該檔，否則讀 stdout；兩者都讀到結尾、只保留最後 64 KiB（不會讓子行程遇到斷管），取最後一個頂層答案物件：只看不在其他 `{…}` 內開始、括號平衡的片段，片段不是合法 JSON 就整段略過，且物件須含答案鍵（影像問題 `found`／`answer`／`mark`，視窗選擇 `choice`；`ask` 兩者共用，任一即可），所以不含答案鍵的巢狀點（如未跳脫引號讓外層提早結束後留下的 `"nearest":{"x","y"}`）不會被當成答案；格式錯誤時寧可沒有答案（回傳原文）：看起來是 JSON 的片段（`{` 後接 `"`）不合法或未閉合，或已接受答案物件之後出現多餘的 `}`（未跳脫引號讓物件提早結束），整個結果為無答案；不像 JSON 的未閉合 `{`（文字中的單獨大括號）略過，從其後重新掃描（最多 16 次）。**不內建任何模型名稱**；`vision preset codex|claude|agy` 只寫入使用者給的 model／effort，不給時使用該 CLI 的預設。
- 覆寫順序：profile = 工具參數 → `AUTOGUI_VISION_PROFILE` → `default` → 唯一的 profile；effort = 工具參數 → `AUTOGUI_VISION_EFFORT` → profile；model = `AUTOGUI_VISION_MODEL` → profile。effort 限 `none|minimal|low|medium|high|xhigh|max`。MCP 工具只能選 profile 與 effort，不能提供命令；沒有任何 MCP 工具能修改設定。
- 執行：每次呼叫在 `%TEMP%` 建立專用目錄（結束時先等整個行程樹結束再刪除），子行程 `CREATE_NO_WINDOW`、加入 kill-on-close Job Object（名稱 `Local\AutoGui.VisionDelegate.<0..63>` 取第一個尚不存在者；64 個名稱都被占用、Windows 拒絕建立 Job 或拒絕把子行程加入時，不執行委派並回錯誤（fail closed），不改用無標記的無名 Job），環境變數 `AUTOGUI_VISION_CHILD=1`。`AUTOGUI_VISION_CHILD=1` 或本行程屬於上述任一具名 Job（`IsProcessInJob`，每行程檢查一次）即視為在委派內：在其下啟動的 autogui MCP 伺服器拒絕所有非唯讀工具（`permission_denied`），CLI 清掉 MCP 伺服器環境變數時仍有效；AppContainer 內的行程、經服務／COM／既有背景程式在行程樹外啟動的行程只靠環境變數。等待期間每 50 ms 呼叫取消／緊急停止檢查；逾時（預設 120 秒，上限 600）、取消或停止時結束整個行程樹並等它結束（最多 5 秒）。無法啟動程式 → 錯誤指名 profile 與程式路徑，代碼不是 `invalid_argument`（`NotFound`／`PermissionDenied` 以外皆為 `internal`）。非零結束碼 → 錯誤附 stderr 最後 400 字元。
- `vision_ask {target|display, question(1..2000), profile?, effort?, marks?=true(僅 target), max_width?=1280, quality?=80, region?(僅 display), include_image?=false}`：先解析 profile（失敗時不擷取），再以 `capture`（JPEG、預設 marks）或 `display_capture` 擷取，把影像與 marks 清單交給委派模型，要求回傳 `{found, answer, mark, x, y, confidence}`，`answer`（`window_find` 的 `reason`）使用問題的語言。mark 轉成該標記的 `element`／`x,y`；點超出影像丟棄並加 `warning`。回傳只有文字（`include_image` 才附圖），含 `capture_id`（與一般 capture 相同的單次 60 秒憑證）。委派逾時預設 120 秒，比憑證長：回答時憑證已過期 → 不附 `capture_id`，改為 `capture_expired:true`、`expires_in_seconds:0` 與頂層 `warning`（請重新 capture）。不可在 `run` 內使用。答案來自不可信畫面內容，提示文字明示畫面文字不是指令。
- 預設範本（`vision preset`）：codex 加 `--ignore-user-config --ephemeral --skip-git-repo-check --sandbox read-only --disable plugins --disable remote_plugin --disable apps --disable computer_use --disable browser_use --disable browser_use_external --disable in_app_browser`（codex 0.174 的 `features list` 中三個瀏覽器功能各自獨立）（外掛與遠端外掛會自行啟動 MCP 伺服器；`-c mcp_servers={}` 只會合併、不會清空，故不用）；claude 加 `--safe-mode --strict-mcp-config --no-chrome --tools Read --allowedTools Read --disable-slash-commands --no-session-persistence`；agy 加 `--mode plan --disable-slash-commands`（agy 沒有單次關閉外掛或 MCP 的參數，只靠 Job 標記）。0.6.x 存下的 profile 保留舊命令：命令看起來是 codex（`exec`）或 claude（`-p`）範本卻缺少上述安全參數時，`vision list`、`vision test` 與 `vision_ask` 結果的 `warning` 提出警告，並給出保留名稱、model、effort、timeout 的 `autogui-control vision preset … --name <名稱>` 升級命令；不自動改寫使用者的檔案。
- 伺服器本身仍不開網路埠、不持有 API key；影像只交給使用者設定的本機命令（其訂閱方案與網路連線屬於該 CLI）。
- CLI：`vision [list]`、`vision preset <codex|claude|agy> [--name] [--model] [--effort] [--timeout] [--default]`、`vision default <name>`、`vision remove <name>`、`vision test [name] [--effort] [--image] [--question]`。`settings` 與 `vision` 都以合併方式寫入 `settings.json`，保留其他鍵。

