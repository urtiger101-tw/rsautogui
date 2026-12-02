//! Individual health checks for the runtime, session and MCP handshake results.
use super::{Check, Status, check, tr};
use crate::help::Lang;
use serde_json::Value;
use std::path::Path;

pub(super) fn check_dll(path: &Path, lang: Lang) -> Check {
    let label = tr(lang, "Runtime DLL", "執行階段 DLL");
    if path.is_file() {
        check(
            "dll",
            label,
            Status::Ok,
            tr(
                lang,
                &format!("found beside EXE: {}", path.display()),
                &format!("與 EXE 同資料夾：{}", path.display()),
            ),
            String::new(),
        )
    } else {
        check(
            "dll",
            label,
            Status::Fail,
            tr(
                lang,
                &format!("not found: {}", path.display()),
                &format!("找不到：{}", path.display()),
            ),
            tr(
                lang,
                "Reinstall, or keep autogui_runtime.dll next to autogui-control.exe",
                "請重新安裝，或把 autogui_runtime.dll 放在 autogui-control.exe 旁",
            ),
        )
    }
}

pub(super) fn check_abi(found: Result<u32, String>, expected: u32, lang: Lang) -> Check {
    let label = tr(lang, "Runtime ABI", "執行階段 ABI");
    match found {
        Ok(v) if v == expected => {
            check("abi", label, Status::Ok, format!("ABI {v}"), String::new())
        }
        Ok(v) => check(
            "abi",
            label,
            Status::Fail,
            format!("DLL ABI {v}, EXE expects {expected}"),
            tr(
                lang,
                "Reinstall so EXE and DLL come from the same package",
                "請重新安裝，讓 EXE 與 DLL 來自同一個套件",
            ),
        ),
        Err(e) => check(
            "abi",
            label,
            Status::Fail,
            e,
            tr(
                lang,
                "Fix the DLL check above first",
                "請先處理上一項 DLL 問題",
            ),
        ),
    }
}

pub(super) fn check_versions(exe: &str, dll: Result<String, String>, lang: Lang) -> Check {
    let label = tr(lang, "Versions match", "版本一致");
    match dll {
        Ok(v) if v.trim() == exe => check(
            "versions",
            label,
            Status::Ok,
            format!("EXE {exe} = DLL {}", v.trim()),
            String::new(),
        ),
        Ok(v) => check(
            "versions",
            label,
            Status::Fail,
            format!("EXE {exe} but DLL {}", v.trim()),
            tr(
                lang,
                "Reinstall so both files come from the same package",
                "請重新安裝，讓兩個檔案來自同一個套件",
            ),
        ),
        Err(e) => check(
            "versions",
            label,
            Status::Fail,
            e,
            tr(
                lang,
                "Fix the DLL checks above first",
                "請先處理上面的 DLL 問題",
            ),
        ),
    }
}

/// Builds the session check from the session_status tool JSON.
pub(super) fn check_session(status: Result<Value, String>, lang: Lang) -> Check {
    let label = tr(lang, "Session ready", "工作階段就緒");
    let value = match status {
        Ok(v) => v,
        Err(e) => {
            return check(
                "session",
                label,
                Status::Fail,
                e,
                tr(
                    lang,
                    "Run: autogui-control session status",
                    "請執行：autogui-control session status",
                ),
            );
        }
    };
    let findings = value["findings"].as_array().cloned().unwrap_or_default();
    let pick = |level: &str| {
        findings
            .iter()
            .filter(|f| f["level"] == level)
            .map(|f| {
                format!(
                    "{}: {}",
                    f["code"].as_str().unwrap_or("?"),
                    f["advice"].as_str().unwrap_or("")
                )
            })
            .collect::<Vec<_>>()
    };
    let blockers = pick("blocker");
    let warnings = pick("warning");
    if let Some(first) = blockers.first() {
        check(
            "session",
            label,
            Status::Fail,
            tr(
                lang,
                "not ready for unattended automation",
                "無法進行無人值守自動化",
            ),
            first.clone(),
        )
    } else if let Some(first) = warnings.first() {
        check(
            "session",
            label,
            Status::Warn,
            tr(lang, "ready with warnings", "可用但有注意事項"),
            first.clone(),
        )
    } else if value["ready"] == true {
        check(
            "session",
            label,
            Status::Ok,
            tr(
                lang,
                "interactive session can capture and send input",
                "互動式工作階段可截圖與送出輸入",
            ),
            String::new(),
        )
    } else {
        check(
            "session",
            label,
            Status::Warn,
            tr(
                lang,
                "unexpected session_status reply",
                "session_status 回應格式不明",
            ),
            String::new(),
        )
    }
}

pub(super) fn check_failsafe(lang: Lang) -> Check {
    check(
        "failsafe",
        tr(lang, "Fail-safe", "Fail-safe"),
        Status::Ok,
        tr(
            lang,
            "always on: primary-monitor corners abort input (no override exists)",
            "永遠啟用：游標移到主螢幕角落即中止輸入（無法關閉）",
        ),
        String::new(),
    )
}

pub(super) fn check_launch_env(value: Option<&str>, lang: Lang) -> Check {
    let label = tr(lang, "app_launch", "app_launch");
    match value {
        Some("1") => check(
            "launch",
            label,
            Status::Warn,
            tr(
                lang,
                "AUTOGUI_ALLOW_LAUNCH=1 in this shell (agents may start programs)",
                "此 shell 設有 AUTOGUI_ALLOW_LAUNCH=1（agent 可啟動程式）",
            ),
            tr(
                lang,
                "Unset it unless you want app_launch",
                "不需要 app_launch 時請取消設定",
            ),
        ),
        _ => check(
            "launch",
            label,
            Status::Ok,
            tr(
                lang,
                "disabled (AUTOGUI_ALLOW_LAUNCH not set to 1)",
                "已停用（AUTOGUI_ALLOW_LAUNCH 未設為 1）",
            ),
            String::new(),
        ),
    }
}

pub(super) fn check_handshake(
    result: Result<(usize, u128), String>,
    expected_tools: usize,
    lang: Lang,
) -> Check {
    let label = tr(lang, "MCP handshake", "MCP 交握");
    match result {
        Ok((n, ms)) if n == expected_tools => check(
            "mcp",
            label,
            Status::Ok,
            format!("initialize + tools/list: {n} tools, {ms} ms"),
            String::new(),
        ),
        Ok((n, ms)) => check(
            "mcp",
            label,
            Status::Fail,
            format!("{n} tools listed, expected {expected_tools} ({ms} ms)"),
            tr(
                lang,
                "Reinstall; the EXE catalogue is inconsistent",
                "請重新安裝；EXE 內的工具目錄不一致",
            ),
        ),
        Err(e) => check(
            "mcp",
            label,
            Status::Fail,
            e,
            tr(
                lang,
                "Run: autogui-control mcp (should wait for input)",
                "請執行：autogui-control mcp（應等待輸入）",
            ),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doctor::test_util::temp;
    use serde_json::json;
    use std::fs;

    #[test]
    fn dll_abi_and_version_checks() {
        let dir = temp("dll");
        let dll = dir.join("autogui_runtime.dll");
        assert_eq!(check_dll(&dll, Lang::En).status, Status::Fail);
        fs::write(&dll, b"x").unwrap();
        assert_eq!(check_dll(&dll, Lang::En).status, Status::Ok);
        assert_eq!(check_abi(Ok(1), 1, Lang::En).status, Status::Ok);
        assert_eq!(check_abi(Ok(2), 1, Lang::En).status, Status::Fail);
        assert_eq!(check_abi(Err("x".into()), 1, Lang::En).status, Status::Fail);
        assert_eq!(
            check_versions("0.1.0", Ok("0.1.0\n".into()), Lang::En).status,
            Status::Ok
        );
        assert_eq!(
            check_versions("0.1.0", Ok("0.2.0".into()), Lang::En).status,
            Status::Fail
        );
    }

    #[test]
    fn session_levels() {
        let blocked = json!({"ready":false,"findings":[{"level":"blocker","code":"locked","advice":"unlock"}]});
        assert_eq!(check_session(Ok(blocked), Lang::En).status, Status::Fail);
        let warn = json!({"ready":true,"findings":[{"level":"warning","code":"rdp","advice":"x"}]});
        assert_eq!(check_session(Ok(warn), Lang::En).status, Status::Warn);
        assert_eq!(
            check_session(Ok(json!({"ready":true,"findings":[]})), Lang::En).status,
            Status::Ok
        );
        assert_eq!(
            check_session(Err("no dll".into()), Lang::En).status,
            Status::Fail
        );
    }

    #[test]
    fn launch_and_handshake_checks() {
        assert_eq!(check_launch_env(Some("1"), Lang::En).status, Status::Warn);
        assert_eq!(check_launch_env(None, Lang::En).status, Status::Ok);
        assert_eq!(
            check_handshake(Ok((19, 5)), 19, Lang::En).status,
            Status::Ok
        );
        assert_eq!(
            check_handshake(Ok((3, 5)), 19, Lang::En).status,
            Status::Fail
        );
        assert_eq!(
            check_handshake(Err("x".into()), 19, Lang::En).status,
            Status::Fail
        );
        assert_eq!(check_failsafe(Lang::Zh).status, Status::Ok);
    }
}
