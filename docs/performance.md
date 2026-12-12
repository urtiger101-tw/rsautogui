# 效能量測（0.6.0）

本文記錄 v0.6.0 模組化拆分完成後的辨識、截圖、MCP 往返、啟動與二進位大小量測結果，並說明如何在自己的機器重現。數字只代表這些合成基準與開發機環境（Windows 11、1920×1080、60 Hz、主螢幕），不是任意畫面的延遲保證；比較前請在同一台機器重跑。0.2.0 的歷史數字已被本文取代：當時的機器與負載不同，絕對值不可直接比較。

## 量測方式

- **辨識**：1920×1080 合成 RGB 或灰階影像，80×40 模板，數字為中位數（median，毫秒）。不含截圖 I/O 與 `Settings::pause`。A/B 比較把 v0.2.0 與 v0.6.0 的 `recognition_bench` 在同一台機器上交錯執行三輪。
- **截圖**：唯讀擷取主螢幕或指定區域，不送出任何滑鼠或鍵盤輸入。
- **啟動**：`autogui-control.exe --help` 的程序啟動到結束；MCP 為 spawn、`initialize`、`tools/list` 與 EOF 的完整往返。
- **MCP 唯讀截圖**：同一個 MCP 程序先 `displays_list`，再重複 `display_capture`（PNG，整個顯示器）；只讀取畫面，不啟用視窗、不送輸入。
- 執行緒：全畫面信心比對最多使用 8 個工作執行緒，並在工作項目之間檢查 fail-safe。

## 辨識（1920×1080，80×40 模板，中位數 ms）

A/B 前兩輪（第三輪受其他程序干擾，未採用）的範圍；兩個版本的辨識核心相同，差異在雜訊範圍內。

| 搜尋 | v0.2.0 | v0.6.0 |
|---|---:|---:|
| 精確比對，RGB 雜訊／UI 圖樣 | 1.75–1.76 / 1.75–2.06 | 1.66–1.75 / 1.69–1.70 |
| 精確比對，灰階雜訊／UI 圖樣 | 3.24–3.28 / 3.46–3.50 | 3.21–3.30 / 3.30 |
| 信心 0.999，RGB | 29.1–29.3 | 26.6–28.7 |
| 信心 0.9，灰階 | 15.8–16.5 | 16.9–19.6 |
| 信心 0.95，RGB UI | 27.5–31.2 | 30.7–32.8 |
| 區域 280×160，信心 0.95 RGB UI | 4.2 | 4.0–4.2 |

全畫面信心比對的尖峰記憶體由約 113 MB 降到約 2.5 MB（每個工作執行緒）。辨識核心使用空間分桶的重疊抑制，並只擷取要求的區域。工作執行緒合併結果時目前以每 1 ms 輪詢一次（同時檢查 fail-safe），因此精確比對（約 1–4 ms）的下限約為 1 ms 的整數倍；信心比對由運算本身主導。

## 截圖：60 Hz 垂直同步量化

截圖後端使用 GDI `BitBlt`（經 xcap），它與顯示器的 60 Hz 更新同步，所以耗時不是連續分布，而是約 16.6 ms（一個更新週期）的整數倍：

| 項目（唯讀，中位數） | 結果 |
|---|---:|
| 32×32 區域 | 約 16.6 ms（最佳 2.4 ms：剛好落在更新點時） |
| 400×300 區域 | 約 16.5–16.7 ms |
| 主螢幕／顯示器全畫面 1920×1080 | 約 33 ms（兩個更新週期） |
| 32×32 區域，加上 MCP 的 `Settings::pause` 25 ms | 約 33.4 ms |

含意：

- 縮小擷取區域只省資料量，不省這一個更新週期；32×32 與 400×300 幾乎一樣快。
- 每次輸入前的 proof 檢查（見下）要擷取一個 32×32 的區域，因此每個 `click_at` 等輸入至少多約 16.6 ms；若再加上輸入層的 `Settings::pause`，就是約 33 ms。唯讀路徑不需要這個暫停。
- `Display::all()`、`validate()` 等顯示器查詢各約 0.05 ms，可忽略。

### Capture proof 的狀態機

`capture` / `display_capture` 回傳的 `capture_id` 是單次使用的 proof，狀態為：

1. **建立**：擷取成功，記錄綁定的視窗或顯示器、影像與 60 秒期限。
2. **有效**：只有 `session_status` 與 `cursor_position` 不會使它失效；新的擷取或其他工具呼叫會使它失效。
3. **使用**：`click_at`、`pointer_move`、`drag`、`drag_path`、`scroll` 檢查綁定、期限、游標與 32×32 區域的像素，**每次嘗試**（不論成功或失敗）都消耗它。
4. **結束**：已消耗、已失效或逾時的 proof 都回傳錯誤，必須重新擷取。

這個檢查的成本就是上表的一次 32×32 擷取，另加比對的 CPU 時間（可忽略）。

## MCP、啟動與影像編碼

| 項目 | 結果 |
|---|---:|
| `autogui-control --help` 冷啟動 | 約 6–9 ms（中位數） |
| MCP `initialize` + `tools/list`（含程序啟動） | 約 18–27 ms；`tools/list` 回應約 70–73 KB（含 outputSchema） |
| MCP `display_capture` PNG，1080p，整個往返 | 約 75–86 ms，回應約 0.65–0.70 MB |
| MCP `display_capture` JPEG，1080p，整個往返 | 約 140 ms，回應約 0.33 MB |
| MCP `display_capture` PNG，400×300 區域 | 約 32 ms，回應約 38 KB |

1080p 的 PNG 往返約 75 ms，其中擷取約 33 ms、PNG 編碼約 12 ms，其餘是 base64、JSON 與管線傳輸。JPEG 的位元組約為 PNG 的一半（真實桌面 277 KB 對 527 KB，q75），影像 token 也較少，但編碼較慢（1080p 約 80 ms，PNG 約 12 ms），所以 JPEG 不是「較快」，而是「較小」：頻寬或 token 是瓶頸時用 `format: jpeg`，要最低延遲或需要無損的小字細節時用 PNG。`max_width` 縮圖本身另需約 25–30 ms。

## 二進位大小

| 檔案 | 大小 |
|---|---:|
| `autogui-control.exe` | 約 774 KiB |
| `autogui_runtime.dll` | 約 3,319 KiB |

（release 建置，取自 bench-run1 的量測；0.2.0 文件記載的 DLL 為 5,560 KiB，該數字已過時。）

## 重現

在儲存庫根目錄執行（需要 Windows、已解除鎖定的桌面；截圖項目會讀取目前主螢幕）：

```powershell
# 建置 release 並輸出人類可讀的表格
pwsh scripts/bench.ps1

# 機器可讀 JSON（腳本或 CI 使用）
pwsh scripts/bench.ps1 -Json

# 已建置時略過建置，並增加啟動與 MCP 次數
pwsh scripts/bench.ps1 -NoBuild -Runs 50

# 略過所有截圖項目（含 MCP display_capture）
pwsh scripts/bench.ps1 -NoCapture

# 只跑記憶體內的辨識案例（不截圖），每案例 5 次
cargo run --release --features opencv --example recognition_bench -- --full-hd --iterations 5
```

`scripts/bench.ps1` 不送出任何輸入；`mcp display_capture png full` 一列只讀取畫面（次數由 `-Iterations` 決定）。`recognition_bench` 支援 `--iterations`、`--json` 與 `--capture`（加入唯讀截圖）。

## 目標與限制

- 專案目標：1080p 截圖 < 200 ms；≤ 80×40 模板的精確比對 < 2 s。以上數字都在目標之內。
- 合成影像不代表真實 App 介面；UI 的抗鋸齒、動畫與壓縮會改變比對成本。
- 信心比對的成本隨模板與搜尋區域大小增加；大區域請用 `LocateOptions::region` 縮小範圍。
- 截圖時間受 xcap 與 Windows GDI 的垂直同步限制；遠端桌面、可變更新率或不同更新率的顯示器會改變量化的間隔，本專案不保證特定顯示卡或遠端桌面的表現。
- 在多個程序同時佔用 CPU 時，辨識與啟動的中位數可上升 30–60%（A/B 第三輪即為例）；請在安靜的機器上比較。
