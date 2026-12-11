//! Local action log (SPEC §22): one JSON line per MCP tool call or CLI
//! command in `%LOCALAPPDATA%\AutoGui\logs\actions-YYYY-MM-DD.jsonl`
//! (local date). It is on by default and switched by
//! [`crate::user_config`]. Nothing leaves the machine.
//!
//! Text the agent types or pastes is never written: `type_text`,
//! `paste_text` and `ui_set_value` text (also inside `run` steps), and the
//! CLI `type`/`paste`/`ui set-value` text, become `"[N chars]"`. Other
//! strings are cut to 300 characters. Files older than 30 days are deleted
//! once per process. A failure to write the log never fails the action.
// The MCP half (tool redaction, outcomes) only exists with the `agent` feature.
#![cfg_attr(not(feature = "agent"), allow(dead_code))]
use serde_json::{Value, json};
use std::io::Write;
use std::time::Duration;

mod clock;
mod redact;
use clock::{now, prune};
pub(crate) use redact::redact_cli_args;
#[cfg(feature = "agent")]
pub(crate) use redact::redact_tool_args;
use redact::{cut, cut_all};

/// CLI commands whose arguments are logged (text commands redacted).
const CLI_COMMANDS: &[&str] = &[
    "list",
    "wait",
    "capture",
    "locate",
    "click",
    "type",
    "paste",
    "screensaver",
    "window",
    "display",
    "ui",
    "session",
    "vision",
];

// ---- writing --------------------------------------------------------------

fn append(entry: Value) {
    let Some(dir) = crate::user_config::log_dir() else {
        return;
    };
    let (date, ts) = now();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    // Prune once per process and again whenever the local date changes.
    static PRUNED: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    if let Ok(mut last) = PRUNED.lock()
        && *last != date
    {
        prune(&dir, &date);
        last.clone_from(&date);
    }
    let Some(mut line) = line_with_time_first(&ts, std::process::id(), &entry) else {
        return;
    };
    line.push(b'\n');
    // One write per line in append mode, so concurrent servers do not interleave.
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(format!("actions-{date}.jsonl")))
    {
        let _ = file.write_all(&line);
    }
}

fn failure(code: String, message: &str) -> Value {
    json!({"ok": false, "code": code, "error": cut(message)})
}

/// `{"ts":…,"pid":…,<entry fields>}` so each line starts with its time.
fn line_with_time_first(ts: &str, pid: u32, entry: &Value) -> Option<Vec<u8>> {
    let rest = serde_json::to_string(entry).ok()?;
    let head = format!("{{\"ts\":{},\"pid\":{pid}", serde_json::to_string(ts).ok()?);
    let body = rest.strip_prefix('{')?;
    let line = if body == "}" {
        format!("{head}}}")
    } else {
        format!("{head},{body}")
    };
    Some(line.into_bytes())
}

/// The logged outcome of an MCP call: `ok`, plus `code` and `error` on
/// failure (also for `run`, which reports a failed step as `isError`).
fn outcome_of(result: &autogui::Result<Value>, code: impl Fn(&autogui::Error) -> String) -> Value {
    match result {
        Ok(value) if value.get("isError").and_then(Value::as_bool) == Some(true) => {
            let content = value.get("structuredContent");
            json!({
                "ok": false,
                "code": content.and_then(|c| c.get("code")).cloned().unwrap_or(Value::Null),
                "error": content
                    .and_then(|c| c.get("message"))
                    .or_else(|| value.pointer("/content/0/text"))
                    .map(cut_all)
                    .unwrap_or(Value::Null),
            })
        }
        Ok(_) => json!({"ok": true}),
        Err(e) => failure(code(e), &e.to_string()),
    }
}

/// One MCP tool call. `window` is the target window's title when known;
/// `in_run` marks a step executed by the `run` tool.
#[cfg(feature = "agent")]
pub(crate) fn record_tool(
    tool: &str,
    window: Option<String>,
    args: Value,
    result: &autogui::Result<Value>,
    elapsed: Duration,
    in_run: bool,
) {
    let mut entry = json!({
        "source": "mcp",
        "tool": tool,
        "args": args,
        "ms": u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
    });
    if let Some(map) = entry.as_object_mut() {
        if let Some(title) = window {
            map.insert("window".into(), cut(&title));
        }
        if in_run {
            map.insert("in_run".into(), Value::Bool(true));
        }
        if let Value::Object(outcome) = outcome_of(result, |e| {
            crate::mcp::errors::report(e).code.as_str().to_owned()
        }) {
            map.extend(outcome);
        }
    }
    append(entry);
}

/// A change of the settings themselves, written before it applies, so
/// switching the log off always leaves a trace.
pub(crate) fn record_settings_change(
    before: &crate::user_config::UserConfig,
    after: &crate::user_config::UserConfig,
) {
    if !(crate::user_config::load().action_log || after.action_log) {
        return;
    }
    append(json!({
        "source": "cli",
        "command": "settings",
        "before": {"overlay": before.overlay, "action_log": before.action_log},
        "after": {"overlay": after.overlay, "action_log": after.action_log},
        "ok": true,
    }));
}

/// One CLI command (not `settings`, `mcp` or internal commands).
pub(crate) fn record_cli(args: &[String], result: &autogui::Result<()>, elapsed: Duration) {
    let Some(command) = args.first() else {
        return;
    };
    if matches!(
        command.as_str(),
        "settings" | "mcp" | "__runtime-version" | "--help" | "-h"
    ) || !crate::user_config::load().action_log
    {
        return;
    }
    let mut entry = json!({
        "source": "cli",
        "command": command,
        "args": redact_cli_args(args),
        "ms": u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
    });
    let outcome = match result {
        Ok(()) => json!({"ok": true}),
        Err(e) => failure(crate::cli::errors::kind(e).to_owned(), &e.to_string()),
    };
    if let (Some(map), Value::Object(outcome)) = (entry.as_object_mut(), outcome) {
        map.extend(outcome);
    }
    append(entry);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_start_with_the_time() {
        let line = line_with_time_first("T", 7, &json!({"tool":"x","ok":true})).unwrap();
        let text = String::from_utf8(line).unwrap();
        assert!(text.starts_with(r#"{"ts":"T","pid":7,"#), "{text}");
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["tool"], "x");
        let empty = line_with_time_first("T", 7, &json!({})).unwrap();
        assert_eq!(String::from_utf8(empty).unwrap(), r#"{"ts":"T","pid":7}"#);
    }

    #[test]
    fn outcomes() {
        let ok: autogui::Result<Value> = Ok(json!({"content":[]}));
        assert_eq!(outcome_of(&ok, |_| String::new()), json!({"ok": true}));
        let batch: autogui::Result<Value> = Ok(json!({
            "isError": true,
            "structuredContent": {"code": "stopped", "message": "stopped"}
        }));
        assert_eq!(outcome_of(&batch, |_| String::new())["code"], "stopped");
        let err: autogui::Result<Value> = Err(autogui::Error::WindowNotFound);
        let outcome = outcome_of(&err, |_| "window_not_found".into());
        assert_eq!(outcome["ok"], false);
        assert_eq!(outcome["code"], "window_not_found");
    }
}
