# rsautogui 效能實測與改善

## v0.7.3 發布前量測與 v0.7.2 的差異

**最明顯的收益來自省掉步驟間等待和不會送出的影像編碼。** 在已開啟的 MCP 連線中，八次游標查詢從 709.14 ms 降到 5.80 ms。需要回傳完整 PNG 時仍需約 50 ms。下表只量工具往返，未包含模型推理、網路和應用程式完成工作的時間。

2026-12-16，單螢幕 1920×1080、60 Hz，Windows 11 Pro 22631，Ryzen 9 3900X，Rust 1.99.0 GNU。比較安裝版 v0.7.2 與從 `2773e52` 加上工作區變更建置的 release。兩個 MCP 程序各自初始化後，以相同 Python 用戶端將案例和版本按亂數順序交錯執行（種子 72）。每組預熱一次，再量 31 次。計時從建立要求到解讀 JSON 回覆，含標準輸入輸出。表中依序為中位數與 P95（第 30 小值），單位 ms。

| 工作負載 | v0.7.2 中位 / P95 | 候選版中位 / P95 |
|---|---:|---:|
| `run` 8 次 `cursor_position`，預設間隔 | 709.14 / 710.59 | 5.80 / 7.04 |
| 同上，明訂 `settle_ms=0` | 5.60 / 6.76 | 5.52 / 6.64 |
| `wait_change` 400×300，逾時 0 秒 | 65.40 / 68.42 | 33.71 / 37.09 |
| 400×300 擷取後比較，候選版重用基準 | 82.05 / 84.74 | 33.71 / 37.57 |
| `run` 全螢幕 PNG，不回圖 | 48.23 / 52.91 | 35.21 / 40.56 |
| `run` 全螢幕 JPEG 75，不回圖 | 106.45 / 111.64 | 31.62 / 36.53 |
| `run` PNG 限寬 960，不回圖 | 53.85 / 57.83 | 30.65 / 37.59 |
| `run` 全螢幕 PNG，回傳最後一張 | 51.85 / 57.36 | 50.38 / 56.40 |

### P0　批次等待與輸出

- 只有整批都是 `cursor_position`、`displays_list` 或 `session_status` 才自動省去間隔。八步少了七次 100 ms 等待。明訂零等待的對照組速度相近。需要定時觀察時明訂間隔。其他批次預設仍為 100 ms。
- 後四列每次只呼叫一次 `display_capture`。`image:"none"` 或非末步的截圖仍會擷取原圖、計算縮放座標、產生憑證及要求的標記資料，但略過縮圖、畫標記、編碼和 Base64。因此不回圖時 PNG、JPEG 的差距只應視為量測波動。16,777,216 像素上限仍適用。12 MiB 編碼限制只檢查實際輸出的圖，原本因丟棄的圖片過大而中斷的批次可能繼續執行。
- `image:"last"` 只傳回最後一步的圖片。實際需要看畫面時，應保留此輸出。每步仍須檢查成功與否。

### P1　個別工具

- `wait_change` 直接抓指定區域。測試使用相對座標 (100,100)，逾時 0 仍會比較一次。重用測試在同一批次以零間隔先擷取同區域、限寬 256，再比較一次。原版另取基準，候選版用 `capture_id:"$last"` 比較第一次擷取後的變化。兩者的基準時刻不同，若需比較較晚的畫面就不要重用。原生測試已驗證靜止、改字及拒絕重用已消耗的憑證。
- MCP `locate` 與 `click_image` 可限定桌面實體像素範圍。原生測試檢查定位、點擊及範圍越界。下文的合成辨識數字只涵蓋 Rust 搜尋，尚未對 MCP 區域辨識量出通用加速倍數。
- 在專用 Win32 Edit 單次測試中，1,125 個 Unicode 純量值逐鍵送出花 1.135 秒，完整讀回需 18.833 秒。另一個支援 ValuePattern 的同類欄位整欄替換並驗值只需 66.19 ms。兩種操作對應用程式觸發的事件不同。另測兩段各 92 字、三批的文字，`chunk_pause_ms` 從 25 改為 5，送完由 118.32 降為 67.90 ms，完整讀回由 402.92 變為 400.97 ms。這些單次實測無法推論所有程式的輸入速度。預設保持原節奏，不自動貼上。[參數及範例](recognition-app-control.md#縮小搜尋與重用基準畫面)

### P2　記憶體與擷取後端

未縮放且不需繪製標記時，直接借用原始 RGB。以 1080p 計算少複製 6,220,800 B，這是單次緩衝區大小，未量測整體記憶體峰值。需要畫標記才取得可修改的副本。批次回傳的圖片區塊也改用移轉所有權。

同機分別建置 `recognition_bench`，各跑 21 次，以下為擷取中位數（ms）。現有 GDI 路徑在三組單次擷取都較快，因此維持原後端。這組測試未評估持續串流、其他 GPU、多螢幕或不同更新率。

| 擷取方式 | GDI | 啟用 `xcap/wgc` |
|---|---:|---:|
| 主螢幕 1920×1080 | 32.98 | 149.76 |
| 400×300 | 16.61 | 133.91 |
| 指定螢幕 1920×1080 | 33.59 | 149.92 |

```powershell
cargo run --locked --release -p autogui --features opencv --example recognition_bench -- --capture --full-hd --iterations 21 --json
cargo run --locked --release -p autogui --features opencv,xcap/wgc --example recognition_bench -- --capture --full-hd --iterations 21 --json
```

---

## v0.7.2 原始量測與改善依據

以下記錄正式版當時的行為及基準。候選版的預設間隔、區域搜尋與編碼行為以上節為準。

**先看工作在等什麼。** 八步唯讀批次的時間幾乎全花在步驟間等待。單張全螢幕 PNG 主要花在擷取，JPEG 則花在編碼。長文字要另外計時到目標程式真的收到內容。這幾種情境的加速方法不同。

| 需求 | 目前做法 → 可直接試的做法 | 本機中位數 | 適用條件 |
|---|---|---:|---|
| 一次讀取 8 次游標位置 | `run` 預設 → `settle_ms=0` | 708.34 → 4.75 ms | 步驟間不必等畫面更新，也不需要固定採樣間隔 |
| 確認已知位置的狀態 | `display_capture` 全螢幕 PNG → 400×300 PNG | 47.59 → 16.31 ms | 目標在範圍內，不需外圍資訊 |
| 在合成 UI 找 80×40 模板 | RGB 信心 0.95 全圖 → 280×160 搜尋區 | 24.54 → 3.88 ms | Rust `LocateOptions::region`，範圍涵蓋所有應考慮的候選 |
| 需要整體構圖，回應要小 | 全尺寸 JPEG 75 → PNG 限寬 960 | 103.71 → 51.31 ms | 本次畫面回應大小接近，但縮圖會失去小字細節 |

上述比較使用現有選項。縮小範圍或解析度會改變可見資訊。這次沒有修改執行檔，也沒有量測模型推理、網路、人工確認或其他主機的排程，無法據此推算整個 Agent 任務的加速倍數。

## 批次操作與啟動

同一個已啟動的 MCP 連線，分別送出 8 次 `cursor_position`，或在一次 `run` 裡放入這 8 步。每種方式各量 21 次，時間包含本機 stdio 和 Python JSON 解析。

| 方式 | 中位數 ms | P95 ms |
|---|---:|---:|
| 單次查詢，供參考 | 0.710 | 0.839 |
| 8 次連續獨立請求 | 4.699 | 5.335 |
| 8 步批次，預設 100 ms | 708.339 | 709.146 |
| 8 步批次，明訂 0 ms | 4.746 | 5.353 |

[批次執行器](https://github.com/urtiger101-tw/rsautogui/blob/v0.7.2/crates/control/src/mcp/batch.rs#L142-L189) 在第二步起每步先等待一次。8 步共 7 段，預設合計 700 ms，約占實測時間的 99%。另一次交錯測試將間隔分別設成 0、50、預設 100 ms，中位數為 5.08、358.71、708.46 ms，符合這個解釋。零等待與連續呼叫的本機耗時很接近。把多步合在一次工具呼叫的好處是有機會省下 Agent 往返。

例如，若只要知道工作階段和游標現況，可將以下引數交給 `run`。實際使用時仍須檢查 `completed`、`stopped_at` 和每步結果。

```json
{
  "settle_ms": 0,
  "steps": [
    {"tool": "session_status"},
    {"tool": "cursor_position"}
  ]
}
```

點擊後若要讀取新內容，請依預期結果使用 `ui_wait` 或 `wait_change`，並檢查是否達成條件。前者的輪詢間隔為 200 ms，後者為 100 ms，單次查詢或擷取本身也要時間。只讀兩次也可能刻意需要間隔，不宜全域改成零。

**程序啟動。** 現有 PowerShell 基準各跑 31 次，`--help` 啟動至退出為 9.62 ms，MCP 從啟動到讀完 `initialize` 和 `tools/list` 為 23.01 ms，清單 76,293 B。後者的計時截止於讀到回應，未含 EOF 結束。另用 Python 每輪重開程序，以 21 輪計算，啟動至第一次 `cursor_position` 的中位數為 18.86 ms，其中首次查詢本身為 7.18 ms，同程序第二次為 1.59 ms。不同客戶端的管線與計時方式有差異。連續工作應重用已建立的連線，尤其是短查詢。新連線要重新取得目標與擷取憑證。

## 畫面擷取與編碼

### 正式版的端到端延遲

同一個 MCP 程序交錯執行，每種 21 次。回應大小包含 JSON 與 Base64。這裡使用 `display_capture`，不含視窗啟用、遮擋檢查和 UI Automation 標記。

| 要求 | 中位數 ms | P95 ms | 回應中位數 B |
|---|---:|---:|---:|
| 全螢幕 PNG | 47.59 | 54.95 | 507,995 |
| 全螢幕 JPEG，品質 75 | 103.71 | 110.61 | 185,060 |
| 全螢幕 PNG，`max_width=960` | 51.31 | 57.45 | 178,913 |
| PNG，400×300 | 16.31 | 22.45 | 23,177 |
| PNG，32×32 | 14.63 | 20.96 | 1,493 |
| 單步 `run`，全螢幕 PNG，`image="none"` | 44.66 | 49.02 | 1,165 |
| 單步 `run`，全螢幕 PNG，`image="last"` | 48.01 | 51.76 | 508,163 |

已知範圍時，先用 `displays_list` 取得同一連線的 `display`，再傳入實體桌面座標的 `region`，例如 `{"left":100,"top":100,"width":400,"height":300}`。這次只需要約三分之一的時間，回應縮小約 95%。若後續使用 `click_at`，座標以回傳圖片的左上角為原點。視窗目標仍應使用綁定該視窗的 `capture`，保留遮擋和焦點檢查。

### 每張圖的時間花在哪裡

在相同版本的隔離 release 建置中加入四個計時點。以下是**另一輪**每種各 21 次的算術平均，依每次請求拆段後再平均，單位為 ms。百分比以同列總時間為分母。各欄獨立四捨五入。

| 情境 | 擷取 | 檢查與備圖 | 中繼資料、編碼與 Base64 | 其餘往返 | 總計 |
|---|---:|---:|---:|---:|---:|
| 1080p PNG | 31.75（63%） | 0.84 | 12.59（25%） | 4.93 | 50.12 |
| 1080p JPEG 75 | 31.53 | 0.83 | 74.37（68%） | 3.41 | 110.14 |
| PNG 限寬 960 | 32.40 | 16.33（29%） | 4.45 | 2.82 | 56.00 |
| PNG 400×300 | 13.46（82%） | 0.06 | 1.09 | 1.75 | 16.35 |
| PNG 32×32 | 11.56（86%） | <0.01 | 0.27 | 1.61 | 13.44 |
| 批次不回圖，1080p PNG | 32.04 | 0.83 | 12.41（26%） | 2.25 | 47.52 |

- **縮圖仍先擷取原圖。** 限寬減少傳輸量，但本次新增約 16 ms 的備圖成本。1080p 原尺寸路徑會複製 6,220,800 B 的 RGB 像素，整段平均仍不到 1 ms，優先度較低。
- **小區域仍有固定開銷。** 400×300 再縮到 32×32 的收益遠小於像素數之比。以 60 Hz 單機的結果，不能把這段全部歸因於垂直同步。若要換擷取後端，先把顯示器驗證、系統讀取、像素轉換與等待分開量。
- **不回圖仍會編碼。** [擷取邏輯](https://github.com/urtiger101-tw/rsautogui/blob/v0.7.2/crates/control/src/mcp/capture.rs#L190-L232) 先完成 `image_result`，[批次執行器](https://github.com/urtiger101-tw/rsautogui/blob/v0.7.2/crates/control/src/mcp/batch.rs#L158-L187) 才挑選要回傳的區塊。額外交錯測試固定 `image="none"`，只將 PNG 改成 JPEG 75。回應分別為 1,164 和 1,166 B，中位數卻從 45.74 增至 109.67 ms。這項成本可直接從程式流程和測量交叉確認。

合成 1080p 畫面的 PNG 編碼測試中，現用的 Level 1 + Sub 平均 13.0 ms、693,074 B，Fast + Sub 為 7.7 ms、1,269,253 B，兩者各編碼 5 次。後者省下 5.3 ms，檔案卻大約多 83%。應用實際傳輸和解析的總時間決定是否更換預設值。

## 圖樣辨識與實際輸入

### 圖樣辨識

`recognition_bench` 在記憶體比對 1920×1080 合成畫面中的 80×40 模板。表中為 31 次中位數，排除畫面擷取、檔案讀取與輸入停頓。

| 案例 | ms |
|---|---:|
| UI 精確 RGB / 灰階 | 1.02 / 1.54 |
| 雜訊精確 RGB / 灰階 | 1.08 / 1.48 |
| 雜訊 RGB 信心 0.999 / 灰階信心 0.9 | 24.83 / 14.60 |
| UI RGB 信心 0.95，全圖 / 280×160 | 24.54 / 3.88 |

同一模板和門檻下，已知搜尋區域讓信心比對快約 **6.3 倍**。全圖精確比對只需約 1 ms，只有像素完全一致才適用。v0.7.2 公開 MCP `locate` 沒有 `region` 參數，不能直接套用 Rust API 的數字。若搜尋區外也可能有相同圖樣，限制範圍會影響歧義判斷。

另一組直接讀取畫面的中位數為主螢幕 33.03 ms、指定顯示器 33.26 ms、400×300 區域 16.37 ms。對精確比對來說，重複抓圖的成本遠高於比對本身。[平行搜尋](https://github.com/urtiger101-tw/rsautogui/blob/v0.7.2/src/locate/parallel.rs#L121-L161) 至多使用 8 條執行緒，等待其他分區時先讓出執行權，1 ms 後才改用 250 µs 的睡眠間隔。實際喚醒時間受系統排程影響。

### 點擊

- [實體 UIA 點擊](https://github.com/urtiger101-tw/rsautogui/blob/v0.7.2/crates/control/src/commands/ui/click.rs#L210-L246) 在既有發行驗證中，以游標已在中心的固定 Win32 按鈕預熱 1 次，另量 10 次，中位數 76.87 ms。計時到 MCP 回覆，測試再確認按鈕收到事件。這條路徑重查元素、位置和遮擋。若控制項支援且符合操作語意，`ui_click` 的 `auto` 會優先使用 UIA 模式，例如 Invoke，實際節省時間尚未量測。
- [影像座標點擊](https://github.com/urtiger101-tw/rsautogui/blob/v0.7.2/crates/control/src/mcp/pointer.rs#L319-L369) 使用不同路徑。`click_at` 在定位游標前後各驗證一次，重新擷取至多 32×32 的局部像素。拖曳還會驗證終點。[唯讀擷取](https://github.com/urtiger101-tw/rsautogui/blob/v0.7.2/crates/control/src/cli/mod.rs#L173-L206) 暫時將 `pause` 設成零，保留安全檢查。不能把兩次 MCP 小圖往返時間加進 UIA 點擊時間。
- 單次 `capture_id` 最長有效 60 秒，綁定來源與畫面。即使操作失敗也應重新觀察再決定是否重試。連點額外檢查目標和游標，兩次按下之間預設間隔 50 ms。不能靠略過驗證、延用舊憑證或重播已部分送出的動作來提速。

### 長文字輸入

既有 [Win32 測試](https://github.com/urtiger101-tw/rsautogui/blob/v0.7.2/tests/live_app_control.rs#L921-L942) 將 `中🙂Rust123` 重複 125 次，共 1,125 個 Unicode 純量值。以下是一筆安裝版實測，兩段共用同一起點。

| 觀測點 | 自開始起算 |
|---|---:|
| MCP `type_text` 回覆已送出 | 1.130 s |
| 測試讀回完整內容相符 | 19.626 s |

**約 18.50 秒（94%）發生在工具回覆之後。** 這段含作業系統排隊、控制項處理，以及測試每 25 ms 輪詢和讀回的成本。單一案例無法區分各項占比，也不能推廣到其他編輯器。

[文字輸入](https://github.com/urtiger101-tw/rsautogui/blob/v0.7.2/crates/control/src/mcp/keyboard.rs#L65-L85) 每塊最多 32 個純量值，每次成功寫入後有 25 ms 暫停。36 塊合計設定 900 ms，約為送出時間的 80%，只占完整實收時間的 4.6%。如果目標允許直接替換整個欄位，可測試 `ui_set_value` 並核對 `value_matches`。需要模擬逐鍵事件的情境應保留 `type_text`。貼上會使用共用剪貼簿，無法保證復原非文字內容，不宜自動切換。

## v0.7.2 量測後的初步建議

| 優先項目 | 作法 | 如何判定有效 |
|---|---|---|
| 1．先調整呼叫方式 | 對無時序依賴的批次明訂零等待。已知範圍時縮小擷取與搜尋區域。 | 同一任務比對中位數、P95、最後狀態與重試率。不得增加誤點、漏判或漏字。 |
| 2．試作不回圖時延後編碼 | 將取得畫面、產生座標與憑證、輸出影像分開。先測只有 `display_capture` 且 `image="none"` 的批次。 | 同畫面交錯比較原版與試作版。上述 12.41 ms 包含中繼資料，僅供估算。須處理原有 12 MiB 編碼上限與錯誤語意，並驗證縮放座標、`$last`、單次使用、過期、取消與失敗停止。 |
| 3．依工作流程深化量測 | 長文記錄第一次與最後一次 `WM_CHAR`、MCP 回覆與完整讀回，分別測 32、256、1,125 字。影像密集任務則拆分擷取後端，測試不同更新率及覆蓋情境。 | 每案先預熱，交錯量至少 30 次，記錄回覆與實收兩個時間。若換擷取後端，需驗證像素、視窗遮擋、焦點、DPI、多螢幕與安全停止。 |

目前缺少使用者任務中各工具的呼叫比例。要排出日常工作總耗時，可按任務累計各步驟的實際經過時間，分開記錄工具內時間、呼叫間隔及結果確認時間。只需記步驟名稱、時間、資料大小與成敗，避免保存截圖、視窗標題和輸入內容。批次與其子步驟不能重複計入。

## 測量環境與重現

2026-12-16，`v0.7.2`（`2773e52`），Windows 11 Pro 22631，Ryzen 9 3900X（12 核心、24 邏輯處理器），單螢幕 1920×1080、60 Hz，Rust 1.99.0、`x86_64-pc-windows-gnu`、release。安裝版啟動器 811,520 B、DLL 3,510,784 B，皆與本機 release 雜湊相符。Claude Fable 5.2 依程式片段與首輪量測獨立分析，另以本機分段和對照測試核對推論。點擊及長文沿用同版發行測試，本次只做唯讀基準。

在 Windows 儲存庫根目錄執行下列命令。需要可擷取的互動式桌面，請先移開敏感內容。只跑合成辨識與啟動測試時，為 `bench.ps1` 加上 `-NoCapture`。

```powershell
cargo build --release --locked --workspace --all-features
cargo build --release --locked --features opencv --example recognition_bench
pwsh -NoProfile -File scripts/bench.ps1 -NoBuild -Runs 31 -Iterations 31 -Json
cargo test --locked --release -p autogui-control-core --all-features --lib png_encode_bench -- --ignored --nocapture
```

專案目標為 1080p 截圖低於 200 ms、80×40 以內模板精確比對低於 2 s。本機對應基準符合目標。畫面內容、背景負載、遠端桌面和更新率會影響結果。[舊版量測與歷史比較](https://github.com/urtiger101-tw/rsautogui/blob/v0.7.2/docs/performance.md) 使用不同環境，不宜直接換算版本提升幅度。

<details>
<summary>重現同一 MCP 連線的比較與分段測量</summary>

下方 Python 3 程式另存為 `bench_stdio.py` 後，執行 `python bench_stdio.py .\target\release\autogui-control.exe`。它讀取第一個顯示器，假設原點為 (0, 0)，不儲存影像、不送出輸入。每個案例預熱一次，接著用固定亂數種子交錯量 21 輪，P95 取排序後第 20 筆。回應大小為整行 JSON 的位元組數，連續 8 個請求取加總。

```python
import json, math, random, statistics, subprocess, sys, time
from collections import defaultdict

p = subprocess.Popen([sys.argv[1], "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
seq = 0
def send(method, params, notify=False):
    global seq
    seq += 1
    msg = dict(jsonrpc="2.0", method=method, params=params)
    if not notify:
        msg["id"] = seq
    p.stdin.write(json.dumps(msg).encode() + b"\n")
    p.stdin.flush()
    if notify:
        return
    while True:
        line = p.stdout.readline()
        if not line:
            raise RuntimeError("server closed")
        obj = json.loads(line)
        if "method" in obj and "id" not in obj:
            continue
        if obj.get("id") != seq or "error" in obj:
            raise RuntimeError(method)
        return obj["result"], len(line)

def tool(name, **args):
    r, size = send("tools/call", dict(name=name, arguments=args))
    if r.get("isError"):
        raise RuntimeError(name)
    data = r["structuredContent"]
    if name == "run" and data["completed"] != len(args["steps"]):
        raise RuntimeError("partial run")
    return data, size

try:
    init, _ = send("initialize", dict(protocolVersion="2025-11-25",
        capabilities={}, clientInfo=dict(name="local-bench", version="1")))
    print("version", init["serverInfo"]["version"])
    send("notifications/initialized", {}, True)
    print("tools", len(send("tools/list", {})[0]["tools"]))
    if not tool("session_status")[0]["ready"]:
        raise RuntimeError("session not ready")
    display = tool("displays_list")[0]["displays"][0]["display"]
    step = dict(tool="cursor_position", arguments={})
    cap = dict(tool="display_capture", arguments=dict(display=display))
    def capture(**kw):
        return tool("display_capture", display=display, **kw)[1]
    def region(w, h):
        return capture(region=dict(left=100, top=100, width=w, height=h))
    cases = {
        "cursor": lambda: tool("cursor_position")[1],
        "serial8": lambda: sum(tool("cursor_position")[1] for _ in range(8)),
        "run8_default": lambda: tool("run", steps=[step]*8)[1],
        "run8_zero": lambda: tool("run", steps=[step]*8, settle_ms=0)[1],
        "png": lambda: capture(),
        "jpeg75": lambda: capture(format="jpeg", quality=75),
        "png960": lambda: capture(max_width=960),
        "png400": lambda: region(400, 300),
        "png32": lambda: region(32, 32),
        "run_none": lambda: tool("run", steps=[cap], image="none")[1],
        "run_last": lambda: tool("run", steps=[cap], image="last")[1],
    }
    rows = defaultdict(list)
    rng = random.Random(72)
    for i in range(22):
        names = list(cases)
        rng.shuffle(names)
        for name in names:
            start = time.perf_counter_ns()
            size = cases[name]()
            ms = (time.perf_counter_ns()-start)/1e6
            if i:
                rows[name].append((ms, size))
    print("case median_ms p95_ms median_bytes")
    for name in cases:
        times, sizes = zip(*rows[name])
        print(name, round(statistics.median(times), 3),
              round(sorted(times)[math.ceil(.95*len(times))-1], 3), statistics.median(sizes))
finally:
    p.stdin.close()
    if p.wait(timeout=10):
        raise RuntimeError("MCP exit")
```

補充對照只保留兩個 `run8` 案例及 `run_none`，再各加一個變體。將 `settle_ms` 設成 50，或將 `cap` 的 `arguments` 加入 `"format":"jpeg","quality":75`。啟動測試每輪建立新程序，從啟動前計時，依序記錄讀完工具清單、第一次及第二次游標查詢的時間，關閉 stdin 後等程序退出。

若需重現分段表，在獨立的 v0.7.2 原始碼副本中，於 `crates/control/src/mcp/capture.rs` 的 `display_capture` 函式加入四次 `Instant::now()`。依序放在呼叫 `capture_region` 前、呼叫成功後、`agent_image` 成功後、`image_result` 成功後。將三個相鄰時間差以奈秒寫到 stderr，勿寫入 MCP stdout。以相同 release 參數重建，僅保留上方七個畫面案例。依呼叫順序配對每筆計時，扣掉預熱輪。其餘往返等於客戶端該次總時間減去三段時間，含工具分派、記錄計時、序列化、管線傳輸及客戶端解析。這是經過時間，不能當成 CPU 使用率。

</details>
