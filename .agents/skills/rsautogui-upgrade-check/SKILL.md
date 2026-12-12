---
name: rsautogui-upgrade-check
description: "驗證 rsautogui Windows 跨版升級、前版 ZIP 升級至候選版，或檢查 Inno Setup 升級與解除安裝。"
---

# rsautogui 跨版升級驗證

1. 先讀 `tests/inno-setup.ps1` 與 `installer/autogui.iss`。連續執行同一個 Setup 只能證明同版重裝。跨版驗證需有兩個不同版本。
2. 核對前一個正式版 ZIP 與同版 `SHA256SUMS.txt`，解壓到新的隔離目錄。對前版和候選版分別檢查 `payload.json` 所列檔案的 SHA-256。缺少可信前版時，將跨版驗證標為 BLOCKED。
3. 確認兩版安裝腳本是否相同。使用各版對應的 Inno 腳本與套件，設定各自的 `AppVersion`、`PackageDir`、`OutputDir`。同一輪共用一個新產生的測試 `AppIdGuid` 和空白測試安裝路徑。禁止使用正式 AppId、實際安裝目錄或真實 Agent 設定。
4. 在隔離目錄先裝前版，再原地升級候選版，不勾選 Agent 任務。每次檢查結束碼、啟動器 `--version --json`、DLL `__runtime-version`、測試登錄項的 `DisplayVersion`，並逐檔對照該版清單與雜湊。
5. 在 `finally` 中只執行本輪測試的解除安裝程式。確認測試登錄項、啟動器及安裝清單已移除，保留復原資料。記錄兩版來源、測試 AppId、結果與限制。使用測試 AppId 重新編譯的結果僅涵蓋該測試包裝及實際套件內容。
