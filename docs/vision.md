# 自動切換視窗與視覺委派模型

AutoGui 新增兩個 MCP 工具：

- `window_find`：自動找到正確的 Chrome、Blender 或其他 App 視窗，同時開了多個視窗時自動判斷並切換。
- `vision_ask`：把截圖交給**你自己設定**的另一個模型（通常是你方案中較快、較便宜的模型，用 medium／low effort）辨識，只把短答案回給主 Agent，節省主模型的圖片 token 與回合。

## window_find

```json
{"name":"window_find","arguments":{"app":"chrome","hint":"Gmail"}}
{"name":"window_find","arguments":{"app":"blender","hint":"scene.blend"}}
{"name":"window_find","arguments":{"app":"browser","hint":"YouTube Studio","ask_model":true}}
{"name":"window_find","arguments":{"app":"blender","wait":30}}
```

| 參數 | 說明 |
|---|---|
| `app` | 友善名稱或執行檔名稱：chrome、edge、firefox、browser（所有瀏覽器）、blender、vscode、notepad、explorer、terminal、word、excel、unity、godot…。友善名稱只比對執行檔；其他名稱沒有符合的 process 時，等 `wait` 用完才改當標題子字串 |
| `title` | 必要的標題子字串 |
| `hint` | 想要的視窗內容：分頁標題、檔名、專案名稱；用來評分，不是硬性條件 |
| `activate` | 預設 `true`：切到前景（最小化時先還原） |
| `search_tabs` / `select_tab` | 預設 `true`：標題都沒有 hint 時，用 UI Automation 讀瀏覽器分頁名稱，找到就選取該分頁（不移動滑鼠） |
| `ask_model` | 分數接近時，交給視覺委派模型依標題與分頁清單決定（不傳截圖） |
| `wait` | 0–30 秒：剛啟動 App 時等待它自己的視窗出現（例如 `{app:"blender", wait:30}`） |
| `dismiss_startup` | 預設 `true`：剛啟動（2 分鐘內）的 Blender 會自動按 Esc 關閉啟動畫面一次 |

評分依據：hint 出現在標題或分頁、前景視窗、最近使用（z-order）、主視窗優先於對話框／工具視窗／其他虛擬桌面的視窗／極小視窗。回傳 `reasons`、`ambiguous`、`decided_by` 與最多 10 個 `candidates`（各有 target）。選錯時，用其他候選的 target 呼叫 `window_control activate`。

### 常見用法

**切到已開啟的 App。** 只有一個視窗時，給 `app` 就夠了：

```json
{"name":"window_find","arguments":{"app":"chrome"}}
```

**同時開了多個視窗。** 加上 `hint` 指定要哪一個。hint 會比對標題；瀏覽器標題沒有時，也會比對背景分頁名稱，並選取符合的分頁：

```json
{"name":"window_find","arguments":{"app":"chrome","hint":"Google One"}}
```

沒給 hint 而分數接近時，回傳 `ambiguous: true`，並選最近使用的視窗（`decided_by: "z-order (most recently used)"`）。從 `candidates` 確認選得對不對；選錯就改用另一個候選的 target。

**剛啟動的 App（例如 Blender）。** 啟動後立刻呼叫，並給 `wait`：

```json
{"name":"window_find","arguments":{"app":"blender","wait":30}}
```

- `wait` 期間每 150 ms 重新尋找，直到 App 自己的視窗出現。
- `blender.exe` 啟動時會先開一個標題是自身路徑的終端機視窗。友善名稱只比對執行檔，所以不會選到這個終端機。
- 剛啟動的 App 常拒絕切到前景，因此啟用失敗時會重試最多 3 秒。
- Blender 啟動未滿 2 分鐘時，會等它滿 4 秒（啟動畫面已畫好），再按 Esc 關閉啟動畫面一次。結果會回報 `startup_dismissed: {"keys":["escape"],"process_age_ms":4000}`；同一個 Blender process 不會再按第二次。要保留啟動畫面時，傳 `dismiss_startup:false`。
- 若是從終端機啟動 Blender，改用同一資料夾內的 `blender-launcher.exe`，就不會多出那個終端機視窗。

| 回傳欄位 | 說明 |
|---|---|
| `target` | 選中的視窗，後續 `capture`、`ui_snapshot`、`click_at` 等工具都用它 |
| `reasons` / `score` | 選它的理由與分數 |
| `ambiguous` / `decided_by` | 是否分數接近，以及最後如何決定：`score`、`z-order (most recently used)` 或 `model` |
| `candidates` | 依排名排列的候選，各有 `target`、`title`、`process`、`score` 與 `reasons` |
| `tab` | 選取的瀏覽器分頁；沒有選取時為 null |
| `startup_dismissed` | 關閉啟動畫面時為 `{keys, process_age_ms}`，否則為 null |

## 視覺委派模型：設定

伺服器**不內建任何模型**，也不持有 API key；它執行你電腦上已登入的 CLI，所以用的是你自己的訂閱方案與模型。設定一次（`<模型>` 換成你方案中的模型名稱；範例不是推薦）：

```powershell
# ChatGPT 方案（Codex CLI）：同一模型，medium 與 low 各一組
autogui-control vision preset codex --name codex-medium --model <模型> --effort medium --default
autogui-control vision preset codex --name codex-low --model <模型> --effort low

# Claude 方案（Claude Code CLI）
autogui-control vision preset claude --name claude --model <模型> --effort low

# Google 方案（Antigravity CLI）
autogui-control vision preset agy --name gemini --model <模型>

autogui-control vision list             # * 為預設；設定有疑似拼錯的鍵時顯示警告
autogui-control vision test codex-low   # 連線測試（文字）
autogui-control vision test codex-medium --image C:\path\shot.png --question "Export 按鈕在哪裡？"
```

不給 `--model`／`--effort` 時，使用該 CLI 自己的預設值。設定寫在 `%LOCALAPPDATA%\AutoGui\settings.json` 的 `vision` 區段，可直接編輯，格式為 `{"default"?, "profiles": {"名稱": {"command": [...], "model_args": [...], "effort_args": [...], "image_args": [...], "model"?, "effort"?, "timeout"?, "description"?}}}`（profile 內未知鍵為錯誤）。`command` 不經 shell 直接執行，可用佔位符 `{model} {effort} {image} {dir} {output} {prompt} {prompt_file}`；元素恰為 `{model_args}`／`{effort_args}`／`{image_args}` 時，只有對應值存在才展開該清單；有 `{output}` 時讀該檔，否則讀 stdout；`vision` 區段中本版不認得的鍵會原樣保留。自訂 profile 可用 `{prompt}`（提示當作參數）或 `{prompt_file}`（提示檔路徑），兩者都沒有時提示經 stdin；`.cmd`／`.bat` 程式（例如 npm 安裝的 CLI）無法接收多行參數，因此 `{prompt}` 會改成一行說明，完整提示經 stdin 傳入。不同的 Agent 主機可以在各自的 MCP `env` 設定中覆寫：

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

回傳 `result {found, answer, mark, element, x, y, confidence}`，`answer` 使用問題的語言。`element` 可直接給 `ui_click`；`x,y` 是影像座標，搭配回傳的 `capture_id` 給 `click_at`（單次、自擷取起 60 秒）。委派呼叫的逾時預設 120 秒（profile `timeout` 最多 600 秒），比 60 秒的擷取憑證長：模型超過 60 秒才回答時，結果帶 `capture_expired:true` 與 `warning`、不附 `capture_id`，請重新 `capture`（或用較低 effort）再點擊。委派模型回答通常需要數秒，因此 `vision_ask` 不能放在 `run` 批次內。

## 安全

- MCP 工具只能選擇你設定的 profile 與 effort，不能提供命令；沒有任何 MCP 工具能修改設定。
- 委派程式不經 shell 執行，放在 Job Object 中，逾時、取消或按 Ctrl+Alt+F12 時整個行程樹會被結束。
- 子行程帶 `AUTOGUI_VISION_CHILD=1`，且放在名為 `Local\AutoGui.VisionDelegate.<n>` 的 Job Object：若委派 CLI 又載入 autogui MCP（即使 CLI 啟動 MCP 伺服器時清掉了環境變數），所有輸入工具都會被拒絕，委派模型只能看、不能操作桌面。限制：AppContainer 內的行程看不到 `Local\` 名稱；委派程式透過服務、COM 或已在執行的背景程式在行程樹外啟動的行程不在 Job 內；這兩種情況只靠環境變數。
- 預設範本關掉委派用不到的外掛與 MCP：codex 範本加 `--ignore-user-config --sandbox read-only --disable plugins --disable remote_plugin --disable apps --disable computer_use --disable browser_use --disable browser_use_external --disable in_app_browser`；claude 範本加 `--safe-mode --strict-mcp-config --no-chrome --tools Read --allowedTools Read --disable-slash-commands`；agy 沒有單次關閉外掛或 MCP 的參數（只有管理員政策或會改動你設定的 `agy mcp disable`），因此只靠上述 Job 標記保護。舊版 CLI 不認得某個 `--disable` 功能名稱時會報錯，請在 settings.json 刪掉該參數。
- **從 0.6.x 升級後請重跑 preset**：舊版存下的 codex／claude profile 仍是舊命令（不含上述參數，codex 的外掛 MCP 伺服器，包括電腦操作用的 `cua_repl`，仍會在委派中啟動）。`vision list`、`vision test` 與 `vision_ask` 的 `warning` 會列出缺少的參數與升級命令，例如 `autogui-control vision preset codex --name codex-low --model <模型> --effort low`（保留原名稱、model、effort、timeout）；AutoGui 不會自動改寫你的設定檔。
- 同一工作階段最多 64 個委派同時執行；Job 名稱都被占用或 Windows 拒絕建立 Job 時，委派不會執行並回傳錯誤，不會在沒有標記的情況下啟動。
- 截圖會送到你設定的模型服務；畫面上的文字視為不可信資料，模型的回答也一樣，不可逆的操作前請先用 `ui_wait`、`wait_change` 或 `capture` 確認。
