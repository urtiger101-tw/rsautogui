# Agent 安裝、MCP 與按需載入 DLL

## 核對下載檔

從[發行頁](https://github.com/urtiger101-tw/rsautogui/releases/latest)取得同一版本的安裝檔與 `SHA256SUMS.txt`。在下載目錄執行以下 PowerShell，使用 ZIP 時把第一行改成 ZIP 檔名。請在解壓縮之前核對，包內的同名檔案用來驗證個別檔案。

```powershell
$file = 'AutoGui-0.7.3-setup.exe'
$entry = @(Get-Content -LiteralPath .\SHA256SUMS.txt | Where-Object { ($_ -split '\s+', 2)[1] -eq $file })
if ($entry.Count -ne 1 -or (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne ($entry[0] -split '\s+')[0]) {
    throw "SHA-256 mismatch or missing entry for $file"
}
"SHA-256 OK  $file"
```

## 安裝

解壓縮整包，執行 `install.cmd`，或執行 `AutoGui-<版本>-setup.exe`（見下方「Inno Setup 安裝程式」）。安裝程式會分別詢問要安裝 **Skill** 與 **MCP** 的 Agent：Skill 可填 `codex,claude,opencode,agy`，MCP 可填 `codex,claude,claude-desktop,opencode,agy`，各自任意組合；兩者留空就是只安裝程式。預設位置為 `%LOCALAPPDATA%\Programs\AutoGui`，不需要管理員權限、不修改 PATH 或 Agent 的批准規則。安裝後重新啟動所選 Agent。

```powershell
# 先預覽
.\install.ps1 -SkillHosts codex,claude -McpHosts codex -Preview
# 無互動安裝
.\install.ps1 -SkillHosts codex,claude -McpHosts codex -NonInteractive
# 只為 Claude Desktop 註冊 MCP（Claude Desktop 不讀取 Skill 目錄）
.\install.ps1 -McpHosts claude-desktop -NonInteractive
# 其他可讀取 SKILL.md 的 Agent
.\install.ps1 -CustomSkillRoots 'C:\my-agent\skills' -NonInteractive
# AGY 舊 CLI 路徑（預設使用 App／CLI 共用目錄）
.\install.ps1 -SkillHosts agy -AgySkillRoot "$HOME\.gemini\antigravity-cli\skills" -NonInteractive
# 只安裝程式
.\install.ps1 -NonInteractive
```

安裝器只寫所選目的地；部分 Agent 本來就會讀取其他 Agent 的共享 Skill 目錄，選項無法禁止宿主這種探索行為。若同名 `autogui-control` Skill 目錄已有檔案，安裝會中止。請先備份並整理該目錄，或取消選取該 Skill。既有的 `autogui` MCP 項目則會保留，其他選項仍會安裝。若舊項目指向不同的 EXE，請核對後只更新該項目。

| Agent | Skill 目錄 | MCP 設定 |
|---|---|---|
| Codex | `$CODEX_HOME/skills`，預設 `~/.codex/skills` | 用已安裝的 `codex mcp add` 更新 `$CODEX_HOME/config.toml` |
| Claude Code | `~/.claude/skills` | `~/.claude.json` 的 `mcpServers.autogui` |
| Claude Desktop | 不安裝 Skill（只支援 MCP） | `%APPDATA%\Claude\claude_desktop_config.json` 的 `mcpServers.autogui`；Microsoft Store 版改用 `%LOCALAPPDATA%\Claude-Data\anthropicpbc.claude_*\claude_desktop_config.json`（存在時優先） |
| OpenCode | `$XDG_CONFIG_HOME/opencode/skills`，預設 `~/.config/opencode/skills` | 同目錄 `opencode.jsonc`（若存在）或 `opencode.json` 的 `mcp.autogui` |
| AGY App／CLI | `~/.gemini/config/skills`（共用全域目錄） | `~/.gemini/config/mcp_config.json` 的 `mcpServers.autogui` |

可用 `-HomeDirectory`、`-InstallDir`、`-CodexHome`、`-OpenCodeHome`、`-ClaudeConfig`、`-ClaudeDesktopConfig`、`-AgyConfig`、`-AgySkillRoot` 指定隔離/自訂位置。`-AgySkillRoot` 是 Skill 父目錄，只在選取 `-SkillHosts agy` 時使用；可指向 CLI 仍支援的 `~/.gemini/antigravity-cli/skills`、`~/.gemini/skills` 或其他共享目錄。安裝器不搬移既有 Skill，解除安裝依原 manifest 的檔案路徑處理，因此舊版安裝仍可用原解除安裝程式移除。

Codex 的 MCP 安裝需要本機 Codex CLI；其餘宿主只寫設定檔。JSONC 以局部插入保留既有註解、格式及其他項目。既有空檔或僅含空白的 JSON MCP 設定，在解析時視為 `{}`；原始 bytes 仍保留備份。若安裝後設定未被修改，解除安裝會逐 byte 還原空檔／空白，而非寫成 `null`；復原備份仍留在 `AutoGui.recovery-*`。

若要解除安裝 ZIP 版本，請執行安裝目錄內的 `uninstall.ps1`。安裝器會備份要修改的 MCP 設定，並記錄安裝後雜湊。解除安裝只刪除未變更的自有檔案、還原未再變更的設定；使用者後來修改過的檔案會保留並明確提示。備份包含原設定，僅留在本機，不會放入發行包。完整解除安裝後，原始設定備份移至程式目錄旁的 `.recovery-<id>` 目錄，讓原位置可重新安裝。升級前先解除安裝；若仍有自行修改的內容，整理後再安裝。

## Inno Setup 安裝程式

`AutoGui-<版本>-setup.exe` 是每位使用者安裝程式（`PrivilegesRequired=lowest`，不需要系統管理員權限），預設安裝到 `%LOCALAPPDATA%\Programs\AutoGui`，不修改 PATH。它只把程式交給隨包的 `install.ps1`：程式檔 SHA-256 核對、安裝清單、Skill 與 MCP 設定與 `install.cmd` 完全相同。安裝程式不在程式目錄寫入任何檔案；解除安裝程式位於程式目錄旁的 `AutoGui.setup\unins000.exe`。

互動安裝時，「Install Skill for」有 Codex、Claude Code、OpenCode、AGY App／CLI 四個選項；「Register MCP server for」另有 Claude Desktop 選項，預設都不勾選，即只安裝程式。

靜默安裝時，任務名稱為 `skill\codex`、`skill\claude`、`skill\opencode`、`skill\agy`、`mcp\codex`、`mcp\claude`、`mcp\claudedesktop`、`mcp\opencode`、`mcp\agy`，以逗號放在 `/TASKS` 中；省略 `/TASKS` 即只安裝程式。

```powershell
# 只安裝程式
.\AutoGui-0.7.3-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
# 為 Claude Code 安裝 Skill 與 MCP，為 Codex 只安裝 Skill，並記錄安裝日誌
.\AutoGui-0.7.3-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /TASKS="skill\claude,mcp\claude,skill\codex" /LOG="$env:TEMP\autogui-setup.log"
```

升級：安裝前會先執行既有程式目錄內的 `uninstall.ps1`（靜默安裝也一樣），依清單移除未變更的檔案並還原 MCP 設定，再安裝新版。若解除安裝後仍有清單與保留檔案，互動安裝會詢問是否把舊程式目錄移到同層的 `AutoGui.preserved-<時間戳>` 再繼續。靜默安裝預設停止，確定要移走並保留舊目錄時可加 `/PRESERVELEFTOVERS=1`。若無法移動，請先關閉使用 AutoGui 的 Agent 和 MCP 主機。

解除安裝：使用「應用程式」中的 AutoGui，或執行 `%LOCALAPPDATA%\Programs\AutoGui.setup\unins000.exe /VERYSILENT`。只移除仍與安裝時雜湊相符的檔案、還原 MCP 設定；使用者修改過的檔案與 `AutoGui.recovery-*` 備份會保留並提示。

Codex MCP 註冊使用已安裝的 codex CLI（`codex mcp add`）。安裝程式依序嘗試目前 PATH、系統與使用者 PATH、`%LOCALAPPDATA%\Programs\OpenAI\Codex\bin\codex.exe`，採用第一個能讀出設定的 CLI，因此無法執行的啟動 shim 會被略過；也可用 `install.ps1 -CodexPath <codex.exe>` 指定。找不到可用的 CLI、`mcp add` 未變更設定或 Codex 已有 `autogui` 項目時，只略過 Codex，其餘照常安裝並顯示提示，若需補登，可執行 `codex mcp add autogui -- "<安裝路徑>\autogui-control.exe" mcp`。若 `mcp add` 改動設定後失敗，安裝器會回復此次安裝，還原原有的 `config.toml` 或移除這次新建的檔案。安裝期間請避免同時編輯設定。

建置安裝程式時請使用支援 `RedirectionGuard` 的 Inno Setup 6。以下指令會先建置，再產生 ZIP 與安裝程式。

```powershell
.\scripts\package.ps1 -Installer
```

預設建置目錄為 `target`，可用 `-TargetDir` 指定另一個目錄。已建置本次原始碼時才使用 `-SkipBuild`。腳本會比對 EXE、DLL 與工作區版本，無法分辨同版號的不同提交。版本取自根目錄 `Cargo.toml`；輸出 `dist\AutoGui-<版本>-setup.exe` 並顯示 SHA-256。ISCC.exe 依序尋找 `-IsccPath`、`$env:ISCC`、`%ProgramFiles(x86)%\Inno Setup 6\ISCC.exe`、`%ProgramFiles%\Inno Setup 6\ISCC.exe`、`%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe`，最後是 PATH 上的 `iscc`；找不到時在建置前失敗。

隔離測試：`tests\inno-setup.ps1 -PackageRoot <payload>` 以測試用 AppId 編譯，只安裝到 `.agent\inno-test-*\program`，不選任何 Agent 任務，完成後解除安裝。

## 診斷與設定片段

`autogui-control doctor` 是唯讀檢查，不送出任何輸入。它檢查 Runtime DLL 與 ABI、EXE／DLL 版本、工作階段是否就緒、各 Agent 的 MCP 註冊（Claude Code、Claude Desktop、Codex、OpenCode、AGY）、Skill 的 `runtime.json`，並以 MCP 進行一次握手。有失敗項時結束碼為 `5`；`doctor --json` 輸出含 `checks` 陣列的 JSON。

```powershell
$exe = "$env:LOCALAPPDATA\Programs\AutoGui\autogui-control.exe"
& $exe doctor
& $exe mcp config --host claude-desktop
```

`mcp config --host` 只把設定片段輸出到 stdout（說明寫到 stderr），不寫入任何檔案，支援 `claude-code`、`claude-desktop`、`codex`、`openai-agents`、`opencode` 與 `agy`。`mcp tools --format` 匯出工具定義，格式為 `mcp`（預設）、`anthropic`、`openai` 或 `openai-chat`。結束碼與全域旗標見 [README](../README.md)。

## DLL 載入

`autogui-control.exe` 是小型啟動程式與 MCP 協定端點。`--help`、MCP `initialize`、`ping`、`tools/list` 不載入 `autogui_runtime.dll`。第一次 `tools/call` 才載入 DLL；CLI 的實際控制命令也會載入。DLL 在該程序存續期間共用，結束連線時釋放暫停租約，模組本身保持映射至程序結束，以保護 Rust TLS/背景清理。

DLL 支援截圖、PNG／JPEG／BMP 圖片、精確與相似度辨識、Win32、鍵鼠及螢幕保護程式。也能讀取二進位 PPM P6。DLL 在程序內共用，無須從網路下載模組。EXE 只從自身旁邊以絕對路徑載入 DLL，依賴搜尋限制在 DLL 目錄與 Windows System32。不要單獨搬移 EXE。

Release 使用 opt-level=s、Thin LTO、單一 codegen unit、移除符號；辨識核心與 rustfft 維持 opt-level=3；保留 panic unwind，讓鍵鼠與暫停 RAII 清理可執行。EXE 大小與 EXE+DLL 總大小分開量測。來源建置：

```powershell
cargo build --release --workspace --all-features --locked
.\scripts\package.ps1 -SkipBuild  # 僅產生 ZIP，若要同時產生安裝程式，請加 -Installer
```

## MCP

命令：`autogui-control.exe mcp`，stdio newline JSON-RPC，stdout 僅協定訊息、stderr 診斷，沒有 TCP 連接埠。支援 2024-11-05、2025-03-26、2025-06-18、2025-11-25 版本。先 initialize，再送 notifications/initialized。工具 schema 在 `mcp-tools.json`，也可用 `mcp tools --format` 匯出為 Anthropic 或 OpenAI 格式。工具失敗時回傳 `isError: true`，`structuredContent` 內含 `code`、`message`、`hint` 與 `retryable`。

提供 29 個工具：`session_status`、`displays_list`、`display_capture`、`window_to_display`、`windows_list`、`window_find`、`window_control`、`window_wait`、`app_launch`、`ui_snapshot`、`ui_click`、`ui_set_value`、`ui_wait`、`capture`、`locate`、`click_image`、`wait_change`、`click_at`、`pointer_move`、`drag`、`drag_path`、`cursor_position`、`scroll`、`type_text`、`paste_text`、`hotkey`、`vision_ask`、`run`、`screensaver`。自動切換視窗與視覺委派模型見 [vision.md](vision.md)。UI Automation 用法見 [ui-automation.md](ui-automation.md)。按 Ctrl+Alt+F12 會讓此連線停止接受輸入，直到 MCP 重新啟動。清單回傳連線專用 target／display；重新列舉會使同類舊參照失效。擷取預設回傳 PNG，也可指定 JPEG，不要求宿主另讀本機檔案。輸入送出後仍須確認 App 的實際結果。指定顯示器與選配驅動見 [虛擬顯示器指南](virtual-display.md)。

`pointer_move`、`drag` 與 `click_at` 共用截圖憑證（`capture` 或 `display_capture` 回傳的 `capture_id`）與截圖內座標。`click_at` 另可指定 `button`（`left`／`right`／`middle`）與 `clicks`（1–3）；`drag` 另有 `to_x`、`to_y`、`button` 與 `duration_ms`（0–5000，預設 300）。`display_capture` 的憑證可用於螢幕層級的指標操作，此時 `target` 與 `display` 須擇一。`cursor_position` 為唯讀。`window_wait` 等待 `present`、`absent` 或 `foreground`（timeout 最多 30 秒）。`windows_list` 可用 `process`、`foreground`、`titled_only` 篩選，回傳 `pid`、`process` 與 `class`。`hotkey` 會先驗證按鍵名稱，再啟用目標視窗，可用 `presses`（1–50）重複。`app_launch` 預設停用；MCP 程序需設定 `AUTOGUI_ALLOW_LAUNCH=1`，且只接受既存的絕對路徑 `.exe`。

每行最大 1 MiB，超過的那一行會被丟棄並回傳 `-32600`（`message exceeds 1 MiB`，id 為 null），連線保持；待處理佇列 16 筆，滿載時回傳 Server busy，保持連線；讀取端產生的錯誤（解析錯誤、重複 id、busy、過長；id 僅在字串或整數時回傳，否則為 null）與一般回覆走同一佇列，不會搶在較早請求的回覆之前，且不計入 16 筆請求上限；佇列總項數上限 1024，達上限時讀取端仍會處理 `notifications/cancelled` 與 EOF，只暫存（最多 16 筆）需要回覆的項目。搜尋 timeout 最大 30 秒，文字最大 4096 個 Unicode scalar；每段最多 32 個字元，段前檢查取消、EOF 及前景，底層逐字 fail-safe 保留。單次原生呼叫/辨識不能中途撤回，段內失焦可能已有部分文字送出。序列處理桌面輸入，避免多工具互相搶焦點。暫停以專屬子程序持有租約，MCP 消失時管線 EOF 觸發還原；強制終止 helper 後，可由 durable journal 與 `screensaver resume` 恢復。

`click_at {target,capture_id,x,y}` 與 `scroll {target,capture_id,x,y,clicks,horizontal?}` 使用最近一次 `capture` 的回傳影像相對座標及一次性憑證（60 秒過期）。座標操作嘗試會消耗憑證。`session_status`、`cursor_position` 與未傳入 `capture_id` 的 `wait_change` 保留憑證。若用 `wait_change` 重用顯示器基準畫面，查驗時即會消耗憑證，`run` 依各步工具的規則處理。畫面變更後請重新擷取。輸入前後檢查目標、前景、視窗／顯示器幾何、游標及點周圍最多 32×32 像素。hover 變色時先重新擷取；局部範圍外與最後檢查後的畫面變化仍須由操作者確認。詳見[座標操作說明](recognition-app-control.md#mcp-截圖座標操作與長文字)。

## 操作提示視窗與動作紀錄

- **提示視窗**：MCP 工具執行時，主螢幕上方中央顯示半透明藍色「Computer use! Don't move!」，第二行為「按 Ctrl+Alt+F12 緊急停止」（依 Windows 介面語言）。視窗為 `WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST`，不接收滑鼠、不搶焦點；以 `WDA_EXCLUDEFROMCAPTURE` 排除於截圖之外（Windows 10 2004 以上）；`windows_list` 也會略過它。最後一次工具呼叫 15 秒後自動隱藏；緊急停止或連線關閉立即隱藏。
- **動作紀錄**：每次 MCP 工具呼叫（包含 `run` 的每一步）與 CLI 命令寫入 `%LOCALAPPDATA%\AutoGui\logs\actions-YYYY-MM-DD.jsonl`。`type_text`、`paste_text`、`ui_set_value` 與 CLI `type`／`paste`／`ui set-value` 的文字只記錄字數（格式錯誤的呼叫除選擇器外全部只記字數），`app_launch` 參數只記個數，`settings` 變更也會記錄；其他字串截斷為 300 字元；不記錄截圖。超過 30 天的檔案自動刪除。紀錄只存在本機，解除安裝不會刪除（屬於使用者資料，可手動刪除 `%LOCALAPPDATA%\AutoGui`）。
- **設定**：`autogui-control settings [overlay on|off] [action-log on|off]`，存於 `%LOCALAPPDATA%\AutoGui\settings.json`，兩者預設開啟；設定檔損毀時視為預設值（不會因此關閉紀錄）。個別主機可在 MCP 設定的 `env` 加上 `AUTOGUI_OVERLAY` 或 `AUTOGUI_ACTION_LOG`（`0`／`1`）覆寫，例如 Claude Code 的 `~/.claude.json`：

```json
"autogui": {"command": "C:\\Users\\<you>\\AppData\\Local\\Programs\\AutoGui\\autogui-control.exe", "args": ["mcp"], "env": {"AUTOGUI_ACTION_LOG": "0"}}
```

## Windows API

`window`/`window_control` 使用 `EnumWindows`、`GetWindowTextW`、`SetForegroundWindow`、`ShowWindow`、`SetWindowPos`、`PostMessageW(WM_CLOSE)`。`move`/`resize` 讀回幾何；Window 保存 HWND 的原程序/執行緒身分。一般鍵鼠透過 Enigo 使用 Win32 輸入；指定顯示器的點擊使用 `SendInput` 的 `MOUSEEVENTF_VIRTUALDESK`。預設主螢幕，可明確指定實體／虛擬顯示器，座標為桌面實體像素；需要無障礙樹時請使用 `ui_snapshot` 或 CLI 的 `ui snapshot`。不提供 OCR、任意 SendMessage 或提權解鎖。

`hide` 後視窗不在可見清單；MCP 可用保留的 target 執行 `show`。CLI 以可見標題搜尋，因此不要用 CLI hide 後期待同一標題搜尋能找回；優先用 MCP 操作 hide/show。

## 官方介面參考

- [MCP lifecycle](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle) 與 [tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools)
- [OpenCode Skills](https://opencode.ai/docs/skills) 與 [MCP](https://opencode.ai/docs/mcp-servers/)
- [Claude Code Skills](https://code.claude.com/docs/en/skills) 與 [MCP](https://code.claude.com/docs/en/mcp)
- [AGY CLI 設定遷移及路徑](https://antigravity.google/docs/cli/gcli-migration/)
- [Antigravity Skills（App／CLI 共享與 CLI 舊路徑）](https://antigravity.google/docs/skills/) 與 [Customization discovery](https://antigravity.google/docs/customization-discovery/)
- Codex 註冊參數以本機 `codex mcp add --help` 為準。

### MCP 連線關閉時

MCP 用戶端關閉 stdin 後，已排入佇列的請求仍會回覆：唯讀工具照常執行，其他會送出輸入或變更狀態的工具一律回傳 `cancelled`。因此可以把整段 JSON-RPC 以管線送入 `autogui-control mcp` 做唯讀檢查。stdin 開頭的 UTF-8 BOM（Windows PowerShell 5.1 會加上）會被忽略。
