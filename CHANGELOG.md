# Changelog

## 0.7.3 — 2026-12-16

### Performance

- `run` now defaults to zero delay when every step is `cursor_position`, `session_status` or `displays_list`. Pass `settle_ms:100` to retain the old sampling interval. Other batches still default to 100 ms.
- Skip resizing, drawing and encoding discarded image blocks. The 12 MiB encoded limit applies only to returned images. Keep original pixels, marks, coordinate mapping and single-use checks. Borrow unscaled RGB buffers where possible.
- Add an optional desktop-pixel `region` to MCP `locate` and `click_image`. Uniqueness is checked inside the selected region.
- `wait_change` reads the requested area directly. An optional `capture_id` consumes a matching display capture as its baseline.
- `type_text` accepts `chunk_pause_ms` (5–25 ms). Omitting it preserves the session pause.

## 0.7.2 — 2026-12-16

### Fixed

- Check the exact cursor position before each press. MCP `click_at` rechecks the destination between clicks and reports interrupted sequences to avoid replaying a click that already reached the app.
- Bind element references to the observed name, role and AutomationId as well as RuntimeId (or the walk index when no RuntimeId is available). A renamed control requires a fresh snapshot.
- For physical UI Automation clicks, verify the control under the cursor after positioning. A sibling covering the centre now stops the click. For composite controls, select the intended child or use a supported UI Automation pattern.

### Verification

- Added Windows regression coverage for cursor drift, stale references, overlapping controls, recovery and native double-click delivery. Updated the live fixture to use the visible capture region and the 29-tool catalog.

## 0.7.1 — 2026-12-12

### Fixed

- If Codex MCP registration changes, creates or removes `config.toml` and then fails, Setup and the ZIP installer now roll back the change with the rest of the installation. If the CLI leaves the file unchanged, the installer warns and continues with the other hosts.
- Packaging checks the launcher and runtime versions against the workspace before producing a ZIP or Setup. Use `-TargetDir` to select a custom Cargo output directory. Packages include the MIT license and only the intended Skill files.

### Documentation and verification

- Updated the Traditional Chinese instructions for download verification, upgrades, MCP connection checks, covered windows and screenshot coordinates.
- Windows CI now packages the build and tests isolated installation profiles. Repository checks also cover documentation links, live-test isolation and the Skill tool list.

## 0.7.0 — 2026-12-11

This release closes a privacy gap found in live testing: a full-screen Remote Desktop window covered the target, and `vision_ask` sent that window's pixels to the model. Several tools now refuse in situations they used to allow; see **Changed**.

### Security

- **`capture`, `vision_ask` and the CLI `capture` refuse a target that another window covers**, instead of returning the covering window's pixels. AutoGui walks the windows in front of the target in z-order and refuses any visible, uncloaked window whose frame overlaps the region. This includes click-through overlays, unless they are fully transparent, and windows of the same app. A 7×7 hit-test grid runs as a second check, both before and after the pixels are read. Excluded from the check: the target's own owned windows, its menus, combo-box lists and tooltips, windows hidden from capture, and overlaps smaller than 4×4 px. `display_capture` is a deliberate screen capture and is unchanged. The refusal is `permission_denied`, not retryable, with a hint.
- **Pointer input is refused where another window covers the target.** `click_at`, `pointer_move`, `drag`, `scroll` and every `drag_path` waypoint are checked when the input is sent, and so is the point `click_image` and the CLI `click` are about to click.
- Window captures, and the proofs taken from them, use the visible frame (DWM extended frame bounds), so they no longer include a strip of the windows behind the target's invisible borders. Template search in a window is limited to that frame too.
- An autogui server started anywhere under a vision delegate refuses input even when the delegate's CLI strips `AUTOGUI_VISION_CHILD` from its environment: each delegate runs in a named job object that the server detects. If no job name is free, the delegate does not start.
- The vision presets turn off the model CLI's own plugins, MCP servers and browser or computer-use features. Codex gets `--disable plugins --disable remote_plugin --disable apps --disable computer_use --disable browser_use --disable browser_use_external --disable in_app_browser`; Claude gets `--safe-mode --no-chrome --tools Read --disable-slash-commands`. Profiles saved by 0.6.x keep their old command. `vision list`, `vision test` and `vision_ask` warn about such a profile and print the `vision preset …` command that upgrades it.
- Inside a vision delegate, the CLI refuses commands that send input, change windows, launch apps or change settings (exit code 5). `screensaver resume` is refused there too. The delegate's MCP server now also allows observe-only calls: `window_control inspect`, `window_find` with `activate:false`, and `run` batches made only of read-only steps.
- If a tool sees Ctrl+Alt+F12 before the background poller does, the whole MCP connection now stops accepting input, as documented.
- Text placed by `paste_text`/`paste` is marked so that it stays out of Windows clipboard history and the cloud clipboard.
- Templates for `locate` and `click_image`, and the `app_launch` working folder, must be paths on a local drive. Network (UNC), device and stream paths, and reserved device names such as `CON` or `COM1`, are refused before any file is opened.
- The action log hides all text of a malformed `run` call, including `run` values outside the schema and unknown step tool names.

### Added

- `window_find` returns `hint_matched`. When a hint matches no window, the candidates are still returned, but nothing is activated, no tab is selected and no startup screen is dismissed.
- `window_find` reads Windows 11 Notepad tabs the same way it reads browser tabs.
- `vision_ask` reports `capture_expired:true`, with a `warning` and no `capture_id`, when the model answered after the 60 s capture proof expired.
- Vision profiles can use a `{prompt_file}` placeholder. CLIs installed as `.cmd`/`.bat` shims (npm installs) now receive multi-line prompts, on stdin.
- The CLI `list` and `wait` commands accept `--titled-only`, as MCP does.
- `scripts/bench.ps1` adds a read-only MCP `display_capture` timing.

### Changed

- `window_find`: on a close call, the window used most recently wins among the windows with the same hint score. A larger window no longer overrides it, and a window that doesn't match the hint can no longer win over the one that does.
- `window_find`: the agent's own terminal no longer wins just because it is in the foreground.
- `window_find`: file extensions and common title words such as "txt" no longer give every title partial hint credit.
- `window_find`: "largest window" compares every window by its restored size.
- `run` rejects `window_find` with `ask_model:true`, as it already rejected `vision_ask`.
- Vision answers come back in the language of the question. A delegate answer that looks like malformed JSON now gives no answer, and the agent gets the raw text, instead of risking a wrong point from a nested object. The answer is read from the end of long CLI output.
- `vision preset`, `default` and `remove` keep keys of the `vision` section they don't know, and `vision list` warns about likely typos.
- A message over 1 MiB no longer ends the MCP session. It is rejected with a JSON-RPC error, and later requests are still served.
- Error replies carry the request's id when it is a valid string or integer. Parse, duplicate-id and busy errors can no longer arrive before the replies to earlier requests. Cancellations still reach a running call when 1024 replies are queued.
- UI Automation errors are marked retryable. When `type_text` fails after typing started, it reports how many characters were sent, keeps the original hint, and is not marked retryable.
- Tool errors for things that were not found no longer start with `io:`. Covered-window refusals explain how to recover.
- The CLI: `list` and `wait` reject unknown `--` options (exit code 2) and print "no windows match" to stderr when nothing matches. Errors no longer start with `io:`, and timeouts give a recovery hint. Window actions, and the `locate` confidence value, are checked before any window lookup. The help says that exit code 5 also covers the Ctrl+Alt+F12 stop.
- MCP tool schemas document every parameter, including `scale`, `confidence`, `exact`, `timeout`, `hotkey` key names and `window_control` geometry. The `capture` descriptions now say that jpeg is about half the bytes but slower to encode than png. `drag_path` is listed wherever capture proofs are described.
- Help, docs and the skill show `--model <model>` instead of a fixed model name. Leaving it out uses the CLI's own default.

### Performance

- Exact template search returns about twice as fast (1.8 → 0.9 ms for RGB, 3.5 → 1.6 ms for grayscale, on a Full HD frame). The search used to sleep 1 ms after the worker bands had already finished.
- Captures and template-search polls no longer wait the 25 ms input pause after each read. A 32×32 window capture drops from about 34 ms to 17 ms. Input keeps its pause.

### Fixed

- `wait_change` no longer uses up the latest capture proof.
- Timed-out or cancelled vision calls no longer leave the screenshot folder in %TEMP%.
- A vision CLI that fails to start reports the profile and program, not "invalid argument".
- Chrome tab names no longer carry the " - Memory usage - …" hover text.
- After `window_find` switches tabs, the result shows the window's new title.
- `window_find` stops at once when the user cancels or presses Ctrl+Alt+F12 during a tab switch.
- not_found messages suggest `app_launch` only when launching is allowed.
- Building the workspace without default features (`cargo build --workspace --no-default-features`) works again: the runtime DLL no longer requires the MCP session when the `agent` feature is off. CI now builds that configuration.
- `docs/performance.md` is refreshed for this version.

## 0.6.2 — 2026-12-11

### Changed

- Docs: `docs/vision.md` has a "常見用法" section for `window_find`: switching apps, choosing among several windows with `hint`, a just-launched app with `wait`, and the returned fields. The README and the Skill point to it.
- The `window_find` tool description now says that friendly app names match the executable only. Another name falls back to a title substring once `wait` has passed.

## 0.6.1 — 2026-12-11

### Added

- `window_find` takes `wait` (0–30 s, default 0) to poll for the window of an app that is still starting. Call `window_find {app:"blender", wait:30}` right after launching Blender.
- `window_find` closes a known startup screen (`dismiss_startup`, default on). Blender's splash used to block the main window until someone pressed Escape or clicked elsewhere. When the chosen window belongs to an app with a known startup screen (currently only Blender) whose process started under 2 minutes ago, `window_find` waits until the process is 4 s old, so the splash has been drawn. It then sends the closing key once per process and connection and reports `startup_dismissed {keys, process_age_ms}`.

### Fixed

- **`window_find` picked the wrong window right after Blender started.** `blender.exe` is a console program: Windows opens a terminal titled `...\blender.exe` before Blender's own window exists. The title fallback matched that terminal, and `window_find` switched to it.
  - Known apps (chrome, blender, vscode, … the friendly names) now match by executable only.
  - Other names fall back to a title substring only after `wait` has passed.
- `window_find` retries activation for up to 3 s while Windows refuses the foreground. A just-started app often does this, which made the first call fail with `permission denied: SetForegroundWindow`.

### Changed

- Internal: `action_log.rs` is split into `redact` and `clock` submodules, and the `mcp/session.rs` tests move to `mcp/session/tests.rs` (the error-mapping tests to `mcp/errors.rs`). This completes the split shipped in 0.6.0, which divided `uia`, `uia_win`, the `locate` tests, `commands/ui`, `mcp/ui`, `overlay`, `commands/session` and the protocol `server` into submodules. No behaviour change.

## 0.6.0 — 2026-12-11

### Added

- **`window_find`** (SPEC §23.1): finds the right window of an app and switches to it, choosing on its own when several match. Examples: two Chrome windows, or Blender's main window next to its Preferences. `app` takes friendly names (chrome, edge, firefox, browser, blender, vscode, notepad, explorer, terminal, word, excel, unity, godot, …) or an exe base name, and falls back to a title substring when no process matches.
  - **Scoring:** the hint in the title or in a browser tab, the foreground window, z-order recency and the main window over owned, tool, cloaked or tiny windows. Minimized windows are measured at their restored size.
  - **Tabs and activation:** browser tab names are read through UI Automation only when no title holds the hint. The best window is activated, and a matching background tab is selected through UIA without moving the mouse.
  - **Result:** `reasons`, `ambiguous` and up to 10 ranked candidates come back with fresh targets. `ask_model:true` lets the user's vision delegate settle a close call from the text list; no screenshot is sent.
- **Vision delegate** (SPEC §23.2): `vision_ask {target|display, question}` captures a window, with Set-of-Mark boxes by default, as JPEG. It hands the image to a separate model that the user configured and returns only text, so the calling agent saves image tokens. The answer is `{found, answer, mark, element, x, y, confidence}` plus a fresh `capture_id` for `click_at`.
  - **Configuration:** no model is built in. Profiles in `settings.json` run the user's own CLI on the user's own plan: `codex exec` for ChatGPT plans, `claude -p` for Claude plans, `agy --print` for Google plans. Each profile sets the model and effort; `AUTOGUI_VISION_PROFILE`, `AUTOGUI_VISION_MODEL` and `AUTOGUI_VISION_EFFORT` override them per host. A tool call may pick a profile and `effort`, but never a command.
  - **Safety:** the delegate runs in a kill-on-close job object, with a timeout and with cancellation and emergency-stop polling. It gets `AUTOGUI_VISION_CHILD=1`, so an autogui MCP server started under it refuses input. The presets also keep the CLI's own MCP servers out: Codex with `--ignore-user-config --sandbox read-only`, Claude with `--strict-mcp-config --allowedTools Read`.
- CLI `autogui-control vision [list] | preset <codex|claude|agy> [--name N] [--model M] [--effort E] [--timeout S] [--default] | default <name> | remove <name> | test [name] [--image F] [--question Q]`.

### Fixed

- `autogui-control settings ...` rewrote `settings.json` with only `overlay` and `action_log`, dropping any other key. It now merges and keeps the other keys, such as `vision`, and it refuses to overwrite a file that is not a JSON object.

## 0.5.1 — 2026-12-11

### Fixed

- **Setup started from a PowerShell 7 terminal**: `AutoGui-<version>-setup.exe` exited 1 when launched from `pwsh`. Setup passed PowerShell 7's `PSModulePath` on to the Windows PowerShell 5.1 that runs `install.ps1` and `uninstall.ps1`, which then could not load `Get-FileHash`. On an upgrade the old uninstall failed as well, so Setup moved the existing installation to `AutoGui.preserved-<timestamp>` and left no working program. Setup and the uninstaller now give the package scripts the Windows PowerShell 5.1 default module path. Launching from Explorer, `cmd` or Windows PowerShell was not affected. `tests/inno-setup.ps1` now also installs, upgrades and uninstalls with Setup started from `pwsh` (skipped when `pwsh` is not installed).

## 0.5.0 — 2026-12-11

### Added

- **Action marker** (SPEC §22): pointer tools (`click_at`, `scroll`, `pointer_move`, `drag`, `drag_path`), `click_image`, `ui_click` and `ui_set_value` briefly show a red ring at the input point with a short English label (`click`, `double-click`, `scroll up 3`, `drag`, `set value`, the UIA method …); drags draw their path and UIA actions frame the element. Pointer markers appear at commit time, after every proof and cursor check and right before the first input event, so they add no delay. The marker is a second click-through, never-focused window on the existing overlay thread, excluded from capture (`WDA_EXCLUDEFROMCAPTURE`; no marker window if that fails), so screenshots, template matching and `wait_change` never see it — nor do OBS or RDP recordings. It lingers 1.2 s (drags: duration + 1.2 s, at most 12 s), follows the existing `overlay` setting, is never shown after the emergency stop and is removed at once by Ctrl+Alt+F12. Labels never contain typed text; `type_text`, `paste_text`, `hotkey` and `window_control` show no marker.
- **Capture Set-of-Mark and JPEG** (SPEC §21): `capture {marks:true}` snapshots the UI Automation tree (500 nodes, depth 20), draws numbered boxes on the returned image only (built-in 5x7 digit glyphs, no new dependency) and returns `marks[]` with `element` ref, `role`, `name`, a `click_at`-ready `x,y` and the desktop `rect` (at most 255, `marks_truncated`). A marked capture starts a new ref generation like `ui_snapshot`. `capture` and `display_capture` also take `format` (`png` default, `jpeg`) and `quality` (1-100, default 75); results report `format` and the 12 MiB limit still applies. The server calls no model and opens no port; the fast-decision-model recipe is documented client-side in the Skill.

### Fixed

- **Window activation under the foreground lock**: `Window::activate` no longer fails with `PermissionDenied("SetForegroundWindow")` whenever another application owns the foreground. A long-lived process such as the MCP server was refused on every call once the user or an earlier tool call had put a different window in front, which broke `locate`, `click_image`, `capture`, `hotkey` and `window_control activate`. When `SetForegroundWindow` is refused, `activate` now attaches to the foreground thread's input queue (`AttachThreadInput`, SPEC §2), brings the window to the top and detaches; the 500 ms foreground confirmation is unchanged. Activation that Windows still refuses (for example an elevated foreground window) returns `PermissionDenied` as before. No synthetic keystrokes are sent and no system setting is changed.

## 0.4.0 — 2026-12-02

### Fixed

- **Emergency stop coverage**: Ctrl+Alt+F12 is now checked on every guarded `AutoGui` path (`after_write`, read-heavy before/after), not only before an action. `Window` operations (`activate`, `move_to`, `resize_to`, `close`, …) and their up-to-500 ms state wait now honour `Settings::stop_key` too and return `Error::Stopped`. The corner fail-safe is unchanged.
- **Launcher/runtime boundary**: the launcher's `check` and `reply` callbacks catch panics instead of unwinding into `autogui_runtime.dll` (a panicking check cancels the call). A runtime reply over 20 MiB now reports that the limit was exceeded instead of "Runtime returned no response". `doctor`'s ABI probe frees the DLL it loads, and a failed load or ABI mismatch no longer leaks a module reference.
- **MCP session depth**: the nesting counter is restored by a `Drop` guard, so a panic inside a tool no longer leaves later calls treated as `run` steps.
- **Clipboard**: `get_text` opens the clipboard before testing for text, so another program clearing it in between yields `Ok(None)` instead of a `GetClipboardData` error. The global lock is released by a guard on every path.
- `Screenshot::region` and `Screenshot::save` return `InvalidArgument` for a pixel buffer whose length does not match its dimensions instead of panicking.

### Changed

- **Breaking (library)**: `autogui::Error` is `#[non_exhaustive]`; downstream `match`es need a wildcard arm.
- **Smaller dependency tree**: `image` is built with only `png`, `jpeg` and `bmp`. `Cargo.lock` drops 71 packages (357 → 286), including `rav1e`, `exr`, `tiff`, `gif`, `image-webp` and `rayon`. `Screenshot::load`/`save` no longer handle other formats (PPM loading is built in and unaffected).
- **Fewer copies and calls**: `Screenshot::save` writes the borrowed buffer, `Screenshot::region` copies row slices, and primary-screen capture drops alpha in place (one full-frame allocation less each). `get_all_windows` no longer re-enters the DPI context per window. Window process-name lookup uses a 512-unit stack buffer with a heap fallback. MCP cancellation polling reads a per-request `AtomicBool` without taking a lock.
- **Workspace**: version, edition, licence and shared dependency versions live in the root `[workspace.package]` / `[workspace.dependencies]`; `scripts/package.ps1` reads the version from there. Workspace lints enable `unsafe_op_in_unsafe_fn` and `clippy::undocumented_unsafe_blocks`, and every `unsafe` block now carries a `// SAFETY:` comment.
- The `app_control` example moved to `crates/control/examples/` (`cargo run -p autogui-control-core --example app_control`), removing the root crate's dev-dependency cycle.
- Internal: `mcp/session.rs` is split into `capture`, `window`, `screensaver`, `pointer`, `keyboard` and `locate` modules, and the launcher's `doctor.rs` into a `doctor/` module. No behaviour change.

## 0.3.1 — 2026-12-02

### Added

- MCP `capture` and `display_capture` take an optional `max_width` (256–16384) that downscales the returned PNG, keeping its aspect ratio, to cut image tokens and model latency. Results also report `image` (returned size) and `scale`. Pointer coordinates stay relative to the returned PNG and are mapped back to desktop pixels. The proof's 32×32 pixel check still uses the full-resolution frame.

### Changed

- Skill: a **Speed** section. Tool calls take about 0.1 s and most of a task's time is the model's turn between calls, so the Skill now says to keep `run` `settle_ms` at 100–300 and wait with `wait_change` / `ui_wait`, to use the hover form (`pointer_move` + `capture`) only when it is needed, and to use `max_width` or a `region` for large captures.

### Fixed

- Library: `AutoGui::drag_to`, `drag_rel` and `drag_path` now release the held mouse button through a `Drop` guard if a custom tween or movement unwinds on panic, while preserving error propagation and avoiding duplicate releases.

## 0.3.0 — 2026-11-28

Features compared against Antigravity Computer Use: accessibility-tree control, change waits, batches, path strokes, clipboard entry and a one-chord emergency stop.

### Highlights

- **UI Automation**: agents read a window's accessibility tree and act on elements by ref, name, role or AutomationId instead of guessing pixels.
- **Emergency stop**: **Ctrl+Alt+F12** stops all input for the MCP connection until the server restarts, alongside the corner fail-safe. It is read by `GetAsyncKeyState` polling; there is still no keyboard hook and nothing is recorded.
- **"Computer use! Don't move!" notice**: while an agent works through MCP, a translucent blue, click-through notice at the top centre of the primary monitor tells people not to touch the mouse and shows the stop chord. It never takes focus and is excluded from screenshots.
- **Action log** (on by default): every MCP tool call and CLI command is appended to `%LOCALAPPDATA%\AutoGui\logs\actions-YYYY-MM-DD.jsonl`; typed and pasted text is reduced to a character count. Switch it off with `autogui-control settings action-log off`.
- **Fewer round trips**: `run` executes 1–8 steps per call; `ui_wait` and `wait_change` replace sleep-and-capture loops.

### Added

- MCP tools (19 → 27):
  - `ui_snapshot`: tree as text plus nodes with `e{gen}-{index}` refs; password values never returned.
  - `ui_click`: Invoke/Toggle/SelectionItem/ExpandCollapse/Focus, or a real click at the element centre.
  - `ui_set_value`: ValuePattern, with a readback.
  - `ui_wait`: text present/absent, with `abort_on`.
  - `wait_change`: frame-diff wait on a window or display; never sends input.
  - `drag_path`: one stroke through 2–256 capture-relative points.
  - `paste_text`: clipboard entry with restore of the previous text.
  - `run`: batched steps; `"$last"` capture ids; stops at the first failure.
- MCP error codes `element_not_found`, `ambiguous_element` and `stopped`.
- CLI `settings [overlay on|off] [action-log on|off]` with `%LOCALAPPDATA%\AutoGui\settings.json`; `AUTOGUI_OVERLAY` / `AUTOGUI_ACTION_LOG` override it per process. Logs older than 30 days are deleted automatically.
- CLI: `ui snapshot|click|set-value|wait <title>` and `paste <title> <text>`, with bilingual help.
- Library:
  - Types and client: `UiAutomation`, `UiSnapshot`, `UiNode`, `UiSelector`, `NameMatch`, `UiAction`, `UiSnapshotOptions` (feature `uia`, Windows only, COM on one MTA worker with call timeouts).
  - `Screenshot::diff` / `FrameDiff`.
  - `AutoGui::drag_path` and `AutoGui::paste`.
  - `autogui::clipboard::{get_text, set_text}`.
  - `autogui::stop::{chord_down, StopLatch}` and `Settings::stop_key` (default on).
  - New `Error` variants `ElementNotFound`, `AmbiguousElement`, `Stopped`, `Clipboard`, `Uia`.
- Docs: `docs/ui-automation.md`; SPEC §18–§21. The Skill now teaches "tree first, pixels when the tree is blind" and what to do after `stopped`.

### Changed

- `hotkey` refuses any chord containing Ctrl+Alt+F12, because synthetic keys would trip the stop latch.
- `type` and `paste` treat later `--json`/`--quiet` as text (global flags go before the command word).
- The MCP timeout hint is generic, since several tools now wait.
- New cargo feature `uia` (on in `autogui-control-core` and the runtime), using the `windows` 0.62 crate for COM only.

### Safety details

- UI Automation actions never run late: if the call is cancelled, stopped or times out before the pattern call starts, it is skipped. A timeout after it starts returns an `unconfirmed:` error (not retryable; re-observe first).
- Element refs are pinned to the UIA RuntimeId, so a ref cannot silently hit a different element after the tree changes.
- If `IsPassword` cannot be read, the element is treated as a password.
- The `ui_click` real-click fallback is clipped to the primary screen and refused when another window covers the point.
- `wait_change` reports `changed: true` with a `reason` when the window loses the foreground or is resized.
- `run` sets `isError` when a step fails, including `stopped`, `fail_safe` and `cancelled`.
- `paste_text` rejects text containing NUL and never errors after the text was delivered; a failed clipboard restore returns `clipboard_restored: false`.

### Fixed

- `install.ps1`, `doctor` and `mcp config --host claude-desktop` now find the Microsoft Store build's Claude Desktop config at `%LOCALAPPDATA%\Claude-Data\anthropicpbc.claude_*\claude_desktop_config.json`. They fall back to `%APPDATA%\Claude`.

## 0.2.3 — 2026-11-22

### Fixed

- Installer: upgrading no longer fails with `MCP server already exists: autogui`. Uninstall keeps any host config edited after installation, and Claude Code edits `~/.claude.json` constantly, so an upgrade found the previous installation's `autogui` entry still present. `install.ps1` now never overwrites an existing JSON host entry: when it already starts this installation's `autogui-control.exe mcp` it is accepted silently; otherwise it is kept and Setup shows a note. Only hosts the installation changed are recorded in the manifest.
- Installer: uninstall now removes every empty directory it recorded. It deduplicated with `Sort-Object Length -Unique`, which treats distinct paths of the same length as duplicates, so directories such as `~/.claude/skills/autogui-control/agents` could remain and block the next installation with `Skill already exists`. `install.ps1` also accepts a Skill directory that contains no files, so upgrades from 0.2.2 (whose uninstall still has the bug) succeed.

## 0.2.2 — 2026-11-21

### Fixed

- Installer: Setup no longer enables Windows RedirectionGuard (Inno Setup 6.7 turns it on by default, and `install.ps1` inherited it). With it on, junctions created by the user were not followed, so the standard Codex CLI under `%LOCALAPPDATA%\Programs\OpenAI\Codex\bin` (a junction) was not found and Codex MCP registration was skipped. Setup runs per user and never elevates.

## 0.2.1 — 2026-11-21

### Fixed

- Installer: Codex MCP registration no longer stops the whole installation. It tries every codex CLI on PATH, then the persisted machine and user PATH, then `%LOCALAPPDATA%\Programs\OpenAI\Codex\bin\codex.exe`, and uses the first one that can read the Codex config, so a launcher shim that cannot run is skipped. If no CLI works, `codex mcp add` fails without writing, or Codex already has an `autogui` entry, only Codex is skipped; Setup finishes and shows the note with the command to register later. `install.ps1 -CodexPath` selects a CLI explicitly.

## 0.2.0 — 2026-11-21

### Highlights

- Agents get structured results: MCP tools carry titles and `outputSchema`, return `structuredContent` on protocol 2025-06-18 and later, and report failures as `{code, message, hint, retryable}`.
- `autogui-control doctor` checks the installation, runtime DLL, session and agent-host registrations without sending input.
- `autogui-control mcp tools` exports tool schemas for Anthropic and OpenAI APIs, and `mcp config` prints registration snippets for six hosts.
- Recognition is much faster: 1080p confidence matching is 7–10× faster, and MCP screenshots are about 3× faster and 43% smaller.
- CLI failures use specific exit codes instead of always 1 (see Changed).

### Added

- CLI: `doctor [--json]` (also `--doctor`); `mcp tools [--format mcp|anthropic|openai|openai-chat]`; `mcp config --host claude-code|claude-desktop|codex|openai-agents|opencode|agy`; `-V/--version [--json]`; global `--json`, `--quiet`, `--no-color` (and `NO_COLOR`), `--lang en|zh` (and `AUTOGUI_LANG`, then the Windows UI language).
- CLI help is bilingual (English and Traditional Chinese) via `help <command>` or `<command> --help`, with "did you mean" suggestions for mistyped commands.
- MCP: tool `title` and `outputSchema`; `structuredContent` alongside the JSON text block (the text block is always kept); structured errors with the codes `invalid_argument`, `window_not_found`, `image_not_found`, `not_found`, `fail_safe`, `permission_denied`, `timeout`, `cancelled`, `unsupported`, `input_failed`, `capture_failed`, `runtime_unavailable` and `internal`; `serverInfo.title`; the `logging` capability with `logging/setLevel`; screensaver lease notifications through `notifications/message`; empty `resources/list`, `resources/templates/list` and `prompts/list`.
- Library: `autogui::prelude` for common imports; `From<Rect>` for `(i32, i32, i32, i32)`.
- Installer: `claude-desktop` MCP host (`%APPDATA%\Claude\claude_desktop_config.json`, key `mcpServers.autogui`) in `install.ps1`, and the Inno Setup task `mcp\claudedesktop`. It is MCP-only.
- Packaging: `scripts/package.ps1` fails when the five workspace manifests have different versions, and ships `docs/performance.md`.

### Changed

- **Exit codes.** Failures no longer always exit 1. `0` ok, `1` operation failed, `2` usage error, `3` window or image not found, `4` timeout, `5` environment blocked (including `PermissionDenied`, for example lost focus, and a failed `doctor`), `6` fail-safe triggered, `70` internal error. Scripts that test for `1` should test for non-zero or the specific code.
- CLI `type` sends text in batches of at most 32 characters and checks foreground and cancellation before each batch.
- MCP `structuredContent` is returned only when the negotiated protocol version is 2025-06-18 or later; older clients keep receiving the text block only.
- Library: `AutoGui` window getters take `&self`.

### Fixed

- Fail-safe and MCP cancellation are checked for the whole parallel image search, and a panicking search thread stops the others.
- `typewrite` checks the fail-safe before each batch of at most 32 characters; MCP display `drag` checks cancellation and the fail-safe every 16 ms while the button is held.
- After MCP stdin closes, already queued requests are still answered: read-only tools run, all other tools return `cancelled`.
- MCP accepts a leading UTF-8 byte-order mark on stdin (sent by Windows PowerShell 5.1 hosts).
- MCP bad arguments return a clean `invalid_argument` error; cancellation is recognised by type, not by message text.
- CLI global flags are recognised before the command word, and after it for every command except `type`, so text such as `--json` is typed as in 0.1.0. `--` ends flag parsing.
- `--lang en` no longer prints Chinese for `session`, `screensaver`, `window`, `capture` and `type`; usage errors are fully localized. "Did you mean" handles swapped letters (`lsit` → `list`).
- `mcp config` prints only the snippet on stdout (valid JSON or TOML) and the guidance on stderr; `--json` returns `{host, file, snippet, command}`.
- `capture`, `type`, `locate` and `click` honour `--json`.
- Ambiguity and race errors (several windows or images match, the window moved) exit `1` with a specific hint instead of `2` with a usage hint.
- `doctor --json` is always English, Windows paths are no longer wrapped, and a stale registration in another host is a warning, not a failure.

### Performance

Median times in milliseconds for a 1920×1080 RGB or grayscale image with an 80×40 template, before and after this release (details and method in [docs/performance.md](docs/performance.md)):

| Search | Before | 0.2.0 |
|---|---|---|
| Exact, RGB noise / UI | 3.00 / 6.37 | 0.88 / 0.86 |
| Exact, grayscale | 3.88 / 10.28 | 1.51 / 1.60 |
| Confidence 0.999, RGB | 248.5 | 25.1 |
| Confidence 0.9, grayscale | 118.8 | 16.1 |
| Confidence 0.95, RGB UI | 246.8 | 25.4 |
| Region 280×160 (exact) | 4.04 | 4.24 (within noise) |

- Peak memory for a full-HD confidence search fell from about 113 MB to about 2.5 MB per worker. Searches use up to 8 threads and poll the fail-safe between work items.
- MCP `capture` PNG at 1080p: 80–102 ms → 27–31 ms, and 1.22 MB → 0.69 MB.
- PNG codec crates build at opt-level 3, making display capture to PNG about 15% faster for about 150 KiB more runtime DLL (5370 → 5560 KiB).
- `--help` cold start is about 4.9 ms; MCP `initialize` plus `tools/list`, including process spawn, is about 15 ms.

### Internal

- CLI and MCP logic moved into `crates/protocol` (`autogui-protocol`: MCP stdio protocol, tool catalogue `tools.json`, config snippets and export) and `crates/control` (`autogui-control-core`). The runtime DLL and the `autogui-control` launcher are thin wrappers. The C exports, CLI commands and 19 MCP tools are unchanged.
- `src/gui.rs` split into `mouse`, `keyboard` and `screen` modules (SPEC §9); Win32 window code moved to `window_win.rs`.
- Integration tests `tests/tween_failsafe.rs`, `tests/locate_synthetic.rs` and `tests/keys.rs`.
- CI (`.github/workflows/ci.yml`): Windows gates (fmt, clippy, tests, release build), the MCP protocol test (`tests/mcp-protocol.ps1`), and a non-blocking Linux compile check.
- `scripts/bench.ps1` (`-Json` for machine-readable output); `recognition_bench` accepts `--iterations`, `--json` and `--capture`.
- Tool catalogue is `crates/protocol/src/tools.json`; the packaged `docs\mcp-tools.json` is unchanged.

### Earlier unreleased changes

- Added MCP `pointer_move`, `drag` and `cursor_position`, and `click_at` accepts `button` (left/right/middle) and `clicks` (1-3). Pointer actions reuse the latest single-use capture proof and its pre-input checks.
- Added MCP `window_wait` (present/absent/foreground, timeout up to 30 s) and `app_launch`. `app_launch` is disabled unless the MCP process sets `AUTOGUI_ALLOW_LAUNCH=1`, and accepts only an existing absolute `.exe`.
- `display_capture` returns a `capture_id`, so screen-level pointer actions can use a display proof; pointer tools take exactly one of `target` or `display`.
- `windows_list` accepts `process`, `foreground` and `titled_only` filters and reports `pid`, `process` and `class`. `hotkey` validates key names before activating the target window and accepts `presses` (1-50).
- Tool errors include recovery hints, for example re-running `windows_list` after `WindowNotFound`.
- Added an Inno Setup per-user installer (`installer/autogui.iss`), built with `scripts/package.ps1 -Installer` (version from `Cargo.toml`, requires Inno Setup 6). It installs only to `%LOCALAPPDATA%\Programs\AutoGui` through `install.ps1`, accepts silent `/TASKS` host selection, and removes an existing installation with its own `uninstall.ps1` before upgrading.
- Fixed installation with existing empty/whitespace MCP JSON while preserving byte-exact uninstall backups. Antigravity skills now default to the shared `.gemini/config/skills`; `-AgySkillRoot` supports legacy/custom locations.
- Fixed restore timing out when a minimized window returns to its previous maximized state; move/resize and display placement still explicitly normalize the window first.
- Added MCP `click_at` and vertical/horizontal `scroll`, bound to the latest single-use window capture for 60 seconds. Input checks target identity, foreground, geometry, display, cursor and a local pixel patch before dispatch; invalid attempts also consume the proof.
- Batched MCP `type_text` into at most 32 Unicode scalar values per foreground/cancellation check, retaining library fail-safe checks and the configured pause per batch. Clipboard paste and UI Automation remain outside this change.

- Added unattended/monitor-less readiness diagnostics: CLI `session status [--json]` (non-zero exit on blockers) and read-only MCP `session_status`. Reports session/console/RDP state, lock, input desktop, cursor access, active displays and a primary-monitor capture probe, with blocker codes such as `no-active-display`, `remote-not-rendering`, `session-not-active`, `locked` and `service-session`. Decision logic is unit-tested on all platforms.
- Added `scripts/rdp-to-console.ps1` (administrator, `-WhatIf`/confirmation) to move an RDP session to the console with `tscon` so the desktop keeps rendering after disconnect, plus `docs/headless.md`.

- Added explicit Windows display snapshots, real display/region PNG capture, display-targeted recognition/clicking with virtual-desktop SendInput coordinates, and Win32 window placement on physical or IDD virtual monitors. Existing primary-monitor defaults and corner fail-safe remain.
- Added three MCP tools (`displays_list`, `display_capture`, `window_to_display`), optional display references for capture/locate/click_image, CLI display commands, and updated Skills. Display identity/geometry is revalidated and stale references are rejected.
- Added an optional pinned VDD/NefCon preparation and administrator installation helper with ZIP hashes, signature checks, one-monitor configuration and owned-device recovery records. Driver downloads/installations are separate from the lazy Rust EXE/DLL and are never triggered by MCP.

- Added a small Windows launcher with an on-demand `autogui_runtime.dll`; help and MCP negotiation/listing run without loading the DLL. Kept all image codecs and library APIs. Release uses size optimization, Thin LTO and symbol stripping while recognition/FFT retain opt-level 3 and unwind cleanup remains enabled.
- Added stdio MCP with eight tools, session window references, PNG image content, checked input, cooperative cancellation and per-connection screensaver pause leases restored on disconnect.
- Exposed Win32 inspect/activate/move/resize/minimize/maximize/restore/hide/show/close in CLI and MCP, including honest WM_CLOSE request semantics.
- Added a bundled `autogui-control` Skill, selectable Codex/Claude/OpenCode/AGY Skill and MCP installation, JSONC-preserving edits, per-file manifests/backups and conservative uninstall/rollback. Added isolated installer, lazy DLL/protocol, and native MCP fixture coverage.

- Added Windows CLI `screensaver status/pause/resume/stop`, configurable pause duration, Ctrl+C/timer/manual restoration, per-logon crash recovery and concurrent-pause protection. No password, timeout or persistent screen-lock setting changes.
- Screensaver commands execute before the input backend is initialized. Stop verifies `.scr` process identity on the dedicated desktop and confirms shutdown; pause reports Windows power/lock transition errors and restores prior state on failure.
- Completed native screen-recognition, click, Unicode input and CLI acceptance after dismissing the screen saver. The disposable classic EDIT fixture now owns its Ctrl+A accelerator; its packed accelerator buffer is explicitly DWORD-aligned for Win32.

- Fixed grayscale arithmetic overflow and false positives on constant-color templates; confidence search now uses per-channel normalization, integer integral images, FFT candidate search and direct candidate verification.
- Replaced quadratic overlap suppression with spatial buckets, and capture only the requested region during screen searches while preserving absolute coordinates.
- Added cooperative fail-safe checks during recognition, drag and repeated input; key/button cleanup still runs at fail-safe corners. `KeyHold` now permits operations through its guard.
- Added scoped physical-pixel DPI handling on Windows, process/thread identity validation for window handles, current-title reads, asynchronous window state requests and state/foreground confirmation.
- Added `app_control` with window/title disambiguation, image revalidation, explicit template scaling, window capture and guarded input. Non-OS builds refuse to operate the CLI.
- Added recognition benchmarks and an ignored native fixture test covering real clicks, Unicode input and CLI operations. Interactive execution is subject to an unlocked Windows desktop.

- `AutoGui::new()` now uses real desktop input through Enigo and primary-monitor capture through XCap; `with_fake` remains for tests.
- Added common image-file loading/saving, including PNG and JPEG, for `Screenshot` and screen locate APIs.
- Implemented normalized cross-correlation for confidence matching behind the `opencv` feature flag.
- Tightened input release handling, screen-region clipping, fail-safe checks after screen reads, and Win32 window validation.
- Reworked the cheat-sheet example and documentation to avoid sending real input when copied or run.

## 0.1.0

- AutoGui instance API: mouse, keyboard, fail-safe, pause, tweens
- FakeBackend for deterministic tests
- Exact template locate on RGB buffers and common raster image files
- Optional normalized cross-correlation matching via the `opencv` feature flag
- Window API: full Win32 module behind `cfg(windows)`; other OS return UnsupportedPlatform
- Examples: cheat_sheet (read-only), spiral_drag (warns before moving)
