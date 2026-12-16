# 畫面辨識與 Windows App 控制

本專案提供 Rust library 和 `autogui-control` 命令列範例。控制目標需要在選定螢幕可見，並且 Windows 已登入、解除鎖定。預設主螢幕；`capture/locate/click` 可在最後加 `--display <完整裝置名稱>`，詳見 [虛擬與實體顯示器](virtual-display.md)。標題查詢會使用不分大小寫的子字串；符合多個視窗時會列出候選並停止。

螢幕保護程式阻擋桌面時，可先使用 `autogui-control screensaver stop`。自動化期間可另開終端執行 `autogui-control screensaver pause 900` 暫停自動啟動；完整說明見 [螢幕保護程式控制](screensaver.md)。

## 建置與使用

在 clone 後的 repository 根目錄執行：

```powershell
cargo build --release --workspace --locked
$control = '.\target\release\autogui-control.exe'
& $control --help
& $control list
& $control capture '目標視窗標題' window.png
& $control locate '目標視窗標題' button.png 0.95 5
& $control click '目標視窗標題' button.png 0.95 5
& $control type '目標視窗標題' '要輸入的繁體中文'
```

`capture`、`locate`、`click`、`type` 都會啟用目標視窗。`type` 會輸入到該視窗目前取得鍵盤焦點的元件；可先用 `click` 點選輸入框。`click` 與 `type` 送出真實輸入，應在你選定的 App 上執行。

`locate`／`click` 的最後三個參數為 `confidence|exact`、重試秒數及模板縮放比例。省略時為 `0.95`、`5`、`1`。例如模板取自 100% 顯示比例，目標元件現在為 125% 大小時，可以先以明確的比例找圖：

```powershell
& $control locate '目標視窗標題' button.png 0.95 5 1.25
```

縮放比例不是自動 DPI 推論；有些 App 會重新排版、改字型或改變圖示，需要重新擷取模板。重試秒數是掃描之間的等待預算，單次掃描及檔案讀取可能讓總耗時超過該值。

## 準備辨識模板

從同一個 App、主題、顯示比例擷取 PNG，裁出含有文字或圖示的區塊。保留足以區分其他元件的特徵；只有單一底色的區塊通常會符合多個位置。不要把整張視窗截圖直接當成某一個按鈕的模板。

Rust 端可以直接擷取已知區域：

```rust
let mut gui = autogui::AutoGui::new()?;
let screenshot = gui.screenshot_region(autogui::Rect::new(300, 220, 100, 40))?;
screenshot.save("button.png")?;
```

座標是主螢幕左上角為原點的實體像素。Windows 的座標呼叫會暫時設定執行緒 DPI awareness 並還原，不會改動宿主 App 的全域 DPI 設定。

## 辨識方式

- `exact`：RGB 像素完全相同。字型反鋸齒、動畫、主題或縮放不同，都可能找不到。
- `confidence`：逐色彩通道的標準化互相關；大範圍使用 FFT 初篩，再對接受的候選逐一重算。分數是相似度，並非成功機率；`1.0` 也不等同於 RGB 完全相等，因為相關係數容許亮度平移。
- 純色模板沒有可用的相關變異數，因此改用 `1 - RMSE / 255` 比較顏色距離。
- `grayscale`：只比亮度，會失去顏色區別；亮色運算已修正為不溢位。
- `region`：只擷取並搜尋指定範圍，結果仍回傳主螢幕絕對座標。範圍超出主螢幕會裁切；模板比有效範圍大會回傳 `InvalidArgument`。
- 多個重疊框以 IoU > 0.3 抑制；`autogui-control` 若最後仍有多個候選，會停止並要求更具辨識性的模板。

大範圍搜尋建議使用 Release 建置與視窗範圍。FFT 需要與搜尋畫面大小相關的額外記憶體；低門檻或大量重複圖樣會產生更多候選，增加複核成本。

## 操作可靠性

`autogui-control` 先選出唯一視窗，還原最小化狀態並確認前景，再在該視窗的可見範圍找圖。點擊前會重新擷取候選區域、複核圖樣、視窗位置與前景狀態。文字輸入會逐字確認前景視窗。Windows 的全域輸入無法與截圖形成原子操作；最後一次檢查和送出輸入之間，仍可能有使用者或 App 改變畫面，因此此工具不保證對快速移動或瞬間切換的 UI 零誤差。

**預設 fail-safe 開啟。把游標移到主螢幕任一角落可中止長時間搜尋、拖曳或重複輸入。** 放開按鍵與滑鼠的清理仍會執行，以免殘留按住狀態。

```rust
let mut held = gui.hold(&["ctrl"])?;
held.click()?;
drop(held); // 反序釋放修飾鍵
```

| 情況 | 結果／處理 |
|---|---|
| 螢幕保護程式、鎖定桌面，游標讀取被 Windows 拒絕 | `PermissionDenied`；恢復互動桌面後再執行 |
| Windows 拒絕切換前景 | 被前景鎖定時，先附加到前景執行緒的輸入佇列（`AttachThreadInput`）再重試一次；仍被拒絕（例如前景是管理員權限視窗）則回傳 `PermissionDenied("SetForegroundWindow")`。不送出模擬按鍵，也不修改系統設定 |
| 視窗在搜尋時移動 | 重新掃描；點擊前移動則中止 |
| 視窗已關閉或換成不同 process/thread 的 handle | `WindowNotFound` |
| 調整大小受 App 最小尺寸限制 | 確認狀態未達成時回傳錯誤，可改用 App 允許的尺寸 |
| 管理員權限 App、保護桌面、部分遊戲 | Windows 可能限制輸入；目前沒有提升權限或繞過保護機制 |
| 背景、最小化或被遮擋的控制項 | 螢幕找圖無法辨識不可見像素，需先顯示目標 |

## MCP 截圖座標操作與長文字

`capture {target,display?,max_width?}` 回傳影像（預設 PNG，可指定 `format:"jpeg"`）、桌面範圍 `region`、圖片尺寸 `image`、縮放比 `scale` 與 `capture_id`。`max_width`（256–16384）會等比例縮小回傳的影像，以節省模型的圖片 token；`display_capture` 也支援此參數。縮小後指標工具仍使用縮小後影像的座標，伺服器會換算回桌面像素，32×32 像素檢查仍以原解析度進行。小而密集的目標請用原解析度。觀察圖片後可直接呼叫：

```json
{"name":"click_at","arguments":{"target":"w1-0","capture_id":"c1","x":120,"y":80}}
```

target／capture_id 必須取自當次連線的真實回應；`x/y` 是回傳影像左上角起算的相對座標，右、下邊界不包含在內。若需捲動，改用 `scroll` 並加 `clicks:-3`（往下）；`horizontal:true` 時正數往右。每次嘗試都消耗憑證，60 秒後過期；新截圖會取代舊憑證。`session_status`、`cursor_position`、未指定 `capture_id` 的 `wait_change` 保留憑證，`run` 依各步工具的規則處理，其他工具會讓舊憑證失效。`display_capture` 也回傳 `capture_id`，是不綁視窗的螢幕層級憑證，僅能搭配 `display`（不可用 `target`）呼叫；它驗證時效、顯示器、32×32 像素與游標，但不驗證前景或游標下的視窗，只應用於桌面、工作列等沒有單一目標視窗的情況。視窗憑證與螢幕憑證不可互用。

### 其他指標與等待工具

- `click_at` 可加 `button`（`left`／`right`／`middle`）與 `clicks`（1–3）。
- `pointer_move {target|display,capture_id,x,y}`：只移動游標（hover、選單），檢查同 `click_at`。
- `drag {target|display,capture_id,x,y,to_x,to_y,button?,duration_ms?}`：起點檢查後按下、移動、放開；`duration_ms` 0–5000，預設 300，任何錯誤路徑都會放開按鍵。
- `cursor_position {}`：唯讀，不會使既有憑證失效。
- `windows_list {title?,process?,foreground?,titled_only?}`：回傳另含 `pid`、`process`、`class`（查詢被拒時為 null）。
- `window_wait {title?,process?,state,timeout?}`：每 100 ms 輪詢 `present`／`absent`／`foreground`（`state` 必填），timeout 0–30 秒（預設 5），逾時為錯誤；會像 `windows_list` 一樣更新 target。
- `hotkey` 可加 `presses`（1–50）；未知按鍵名稱會在啟用視窗前就被拒絕。
- `app_launch {path,args?,cwd?,wait_title?,timeout?}`：只接受本機磁碟機絕對路徑的 `.exe`（不接受 UNC／裝置路徑；不經 shell；拒絕 `.cmd`／`.bat`／`.ps1`／`.lnk`，最多 32 個參數），**預設停用**，須在 MCP 伺服器環境設定 `AUTOGUI_ALLOW_LAUNCH=1`，否則回傳 `PermissionDenied`。回傳 pid；指定 `wait_title` 時會等待視窗並回傳 target。

CLI 對應：`autogui-control list [標題] [--process 名稱] [--foreground]`、`autogui-control wait <標題> [present|absent|foreground] [秒] [--process 名稱]`。錯誤訊息附帶復原建議。

送出事件前檢查原 target 身分、前景、視窗／顯示器幾何、游標、取消訊號及座標周圍最多 32×32 像素，移鼠後再檢查。hover／動畫導致像素變動時會拒絕；游標可能已移到目的地，重新擷取後再判斷。此局部比對無法偵測範圍外的語意變化，也無法消除最後檢查至系統輸入間的狀態變動；每次操作後仍須截圖確認。

`type_text` 每段最多 32 個 Unicode scalar，段前檢查取消及前景，段後依設定暫停。底層逐字 fail-safe 保留；失焦或取消時可能已有部分文字送出。每段預設暫停 25 ms。確認接收端能跟上才調整 `chunk_pause_ms`（5–25）。若要整欄替換且控制項支援 ValuePattern，優先用 `ui_set_value`，核對 `value_matches` 和應用程式結果。需要逐鍵事件時保留 `type_text`。只有確定允許改動剪貼簿時才選 `paste_text`，非文字內容無法自動復原。

### 縮小搜尋與重用基準畫面

MCP `locate`、`click_image` 的 `region` 使用桌面實體像素 `{left,top,width,height}`，次螢幕的左上角可以是負值。範圍必須完全位於指定顯示器上的可見目標內，並容納縮放後的模板。只在該範圍內檢查重複結果。若無法排除區外同名按鈕，先搜尋完整視窗。視窗移動後須重新確認範圍。

`run` 只包含 `cursor_position`、`session_status`、`displays_list` 時預設不等待，其餘批次預設每步間隔 100 ms。需要固定採樣間隔時明確傳入 `settle_ms`。預設 `image:"none"` 保留座標、標記資料和憑證，略過影像輸出。需要檢視像素時，讓截圖成為最後一步並傳 `image:"last"`。

例如監看一個已知區域時，以下是 `run` 的引數。先用 `displays_list` 查得顯示器代號，替換兩處 `d1` 並依實際螢幕調整矩形。檢查 `completed` 和各步的 `ok` 後，再讀取第二步的 `result.changed`。

```json
{
  "settle_ms": 0,
  "steps": [
    {"tool": "display_capture", "arguments": {
      "display": "d1", "region": {"left": 100, "top": 100, "width": 400, "height": 300}
    }},
    {"tool": "wait_change", "arguments": {
      "display": "d1", "capture_id": "$last", "timeout": 2
    }}
  ]
}
```

`wait_change` 使用最近 60 秒內同一顯示器尚未使用的憑證，以原始解析度比較該區域。查驗時即消耗憑證，代號不符也可能失效。此時省略 `target`、`region`、`settle_ms`。輸入操作會使舊憑證失效，後續點擊前必須重新觀察。未指定憑證時仍會擷取新基準，選用的 `region` 改以影像左上角為原點，使用 `{x,y,width,height}`。

## 驗證

```powershell
cargo test --workspace --all-features
cargo test --no-default-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo fmt --all -- --check
cargo run --release --features opencv --example recognition_bench -- --full-hd
```

真實互動測試會建立自己專用的 Win32 視窗，用按鈕收到的事件及輸入框讀回的文字驗收，並在結束時關閉該測試視窗：

```powershell
cargo build --workspace
$env:AUTOGUI_LIVE = '1'
$env:AUTOGUI_CONTROL_EXE = (Resolve-Path .\target\debug\autogui-control.exe).Path
$env:AUTOGUI_EVIDENCE_DIR = (Join-Path (Get-Location) '.agent\live-evidence')
cargo test --all-features --test live_app_control -- --ignored --nocapture
```

首次實機驗收曾被 Windows `Screen-saver` 輸入桌面阻擋。新增停止功能後，可使用上述命令在自己的 Windows 桌面重現自建視窗辨識、真實點擊、Unicode 輸入、修飾鍵與 CLI 操作驗收。

## 實作參考

- [RustFFT 官方文件](https://docs.rs/rustfft/6.4.1/rustfft/)
- [SetThreadDpiAwarenessContext](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setthreaddpiawarenesscontext)
- [ShowWindowAsync](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-showwindowasync)
- [SetWindowPos 的非同步旗標](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowpos)
