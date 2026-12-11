# 自動切換視窗與視覺委派模型

AutoGui 新增兩個 MCP 工具：

- `window_find`：自動找到正確的 Chrome、Blender 或其他 App 視窗，同時開了多個視窗時自動判斷並切換。
- `vision_ask`：把截圖交給**你自己設定**的另一個模型（例如 GPT-6.2 Sol medium／low）辨識，只把短答案回給主 Agent，節省主模型的圖片 token 與回合。

## window_find

```json
{"name":"window_find","arguments":{"app":"chrome","hint":"Gmail"}}
{"name":"window_find","arguments":{"app":"blender","hint":"scene.blend"}}
{"name":"window_find","arguments":{"app":"browser","hint":"YouTube Studio","ask_model":true}}
```

| 參數 | 說明 |
|---|---|
| `app` | 友善名稱或執行檔名稱：chrome、edge、firefox、browser（所有瀏覽器）、blender、vscode、notepad、explorer、terminal、word、excel、unity、godot…；沒有符合的 process 時改當標題子字串 |
| `title` | 必要的標題子字串 |
| `hint` | 想要的視窗內容：分頁標題、檔名、專案名稱；用來評分，不是硬性條件 |
| `activate` | 預設 `true`：切到前景（最小化時先還原） |
| `search_tabs` / `select_tab` | 預設 `true`：標題都沒有 hint 時，用 UI Automation 讀瀏覽器分頁名稱，找到就選取該分頁（不移動滑鼠） |
| `ask_model` | 分數接近時，交給視覺委派模型依標題與分頁清單決定（不傳截圖） |
| `wait` | 0–30 秒：剛啟動 App 時等待它自己的視窗出現（例如 `{app:"blender", wait:30}`） |
| `dismiss_startup` | 預設 `true`：剛啟動（2 分鐘內）的 Blender 會自動按 Esc 關閉啟動畫面一次 |

評分依據：hint 出現在標題或分頁、前景視窗、最近使用（z-order）、主視窗優先於對話框／工具視窗／其他虛擬桌面的視窗／極小視窗。回傳 `reasons`、`ambiguous`、`decided_by` 與最多 10 個 `candidates`（各有 target）。選錯時，用其他候選的 target 呼叫 `window_control activate`。

## 視覺委派模型：設定

伺服器**不內建任何模型**，也不持有 API key；它執行你電腦上已登入的 CLI，所以用的是你自己的訂閱方案與模型。設定一次：

```powershell
# ChatGPT 方案（Codex CLI）：GPT-6.2 Sol，medium 與 low 各一組
autogui-control vision preset codex --name sol-medium --model gpt-6.2-sol --effort medium --default
autogui-control vision preset codex --name sol-low --model gpt-6.2-sol --effort low

# Claude 方案（Claude Code CLI）
autogui-control vision preset claude --name haiku --model claude-haiku-5-5 --effort low

# Google 方案（Antigravity CLI）
autogui-control vision preset agy --name gemini --model <你方案中的模型>

autogui-control vision list           # * 為預設
autogui-control vision test sol-low   # 連線測試（文字）
autogui-control vision test sol-medium --image C:\path\shot.png --question "Export 按鈕在哪裡？"
```

不給 `--model`／`--effort` 時，使用該 CLI 自己的預設值。設定寫在 `%LOCALAPPDATA%\AutoGui\settings.json` 的 `vision` 區段，可直接編輯（格式見 SPEC §23.2）。不同的 Agent 主機可以在各自的 MCP `env` 設定中覆寫：

| 環境變數 | 作用 |
|---|---|
| `AUTOGUI_VISION_PROFILE` | 這個主機預設使用的 profile |
| `AUTOGUI_VISION_MODEL` | 覆寫模型名稱 |
| `AUTOGUI_VISION_EFFORT` | 覆寫推理強度（none/minimal/low/medium/high/xhigh/max） |

## vision_ask

```json
{"name":"vision_ask","arguments":{"target":"w3-0","question":"Render 是否完成？"}}
{"name":"vision_ask","arguments":{"target":"w3-0","question":"點哪裡可以匯出 FBX？","effort":"low"}}
{"name":"vision_ask","arguments":{"display":"d1-0","region":{"left":0,"top":0,"width":1280,"height":720},"question":"畫面上有錯誤訊息嗎？"}}
```

回傳 `result {found, answer, mark, element, x, y, confidence}`。`element` 可直接給 `ui_click`；`x,y` 是影像座標，搭配回傳的 `capture_id` 給 `click_at`（單次、自擷取起 60 秒）。委派模型回答通常需要數秒，因此 `vision_ask` 不能放在 `run` 批次內。

## 安全

- MCP 工具只能選擇你設定的 profile 與 effort，不能提供命令；沒有任何 MCP 工具能修改設定。
- 委派程式不經 shell 執行，放在 Job Object 中，逾時、取消或按 Ctrl+Alt+F12 時整個行程樹會被結束。
- 子行程帶 `AUTOGUI_VISION_CHILD=1`：若委派 CLI 又載入 autogui MCP，所有輸入工具都會被拒絕，委派模型只能看、不能操作桌面。預設的 codex 範本另加 `--ignore-user-config --sandbox read-only`，claude 範本加 `--strict-mcp-config --allowedTools Read`。
- 截圖會送到你設定的模型服務；畫面上的文字視為不可信資料，模型的回答也一樣，不可逆的操作前請先用 `ui_wait`、`wait_change` 或 `capture` 確認。
