//! Redaction for the action log: typed or pasted text becomes a character
//! count and other strings are cut, so the log never holds what the agent typed.
use super::CLI_COMMANDS;
use serde_json::{Map, Value, json};

const MAX_STRING: usize = 300;

/// Tools whose `text` argument is typed or pasted into an application.
const TEXT_TOOLS: &[&str] = &["type_text", "paste_text", "ui_set_value"];

/// Keys that only select a window or element. For text tools, unknown
/// tools and malformed `run` steps every other string is reduced to a
/// character count, so text can never slip through under another key.
const SELECTOR_KEYS: &[&str] = &[
    "target",
    "element",
    "name",
    "name_match",
    "role",
    "automation_id",
];

/// The serialized `args` above this size are replaced by their length.
const MAX_ARGS_BYTES: usize = 8 * 1024;

fn chars(text: &str) -> Value {
    Value::String(format!("[{} chars]", text.chars().count()))
}

fn cut_str(text: &str) -> String {
    if text.chars().count() <= MAX_STRING {
        text.to_owned()
    } else {
        let head: String = text.chars().take(MAX_STRING).collect();
        format!("{head}…")
    }
}

pub(super) fn cut(text: &str) -> Value {
    Value::String(cut_str(text))
}

/// Cuts long strings everywhere in a JSON value.
pub(super) fn cut_all(value: &Value) -> Value {
    match value {
        Value::String(s) => cut(s),
        Value::Array(items) => Value::Array(items.iter().map(cut_all).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), cut_all(v)))
                .collect::<Map<_, _>>(),
        ),
        other => other.clone(),
    }
}

/// Every string becomes `"[N chars]"`, at any depth.
fn hide_all(value: &Value) -> Value {
    match value {
        Value::String(s) => chars(s),
        Value::Array(items) => Value::Array(items.iter().map(hide_all).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), hide_all(v)))
                .collect::<Map<_, _>>(),
        ),
        other => other.clone(),
    }
}

/// Selector keys stay readable; everything else is hidden.
fn hide_except_selectors(args: &Value) -> Value {
    match args {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| {
                    let shown = if SELECTOR_KEYS.contains(&k.as_str()) {
                        cut_all(v)
                    } else {
                        hide_all(v)
                    };
                    (k.clone(), shown)
                })
                .collect::<Map<_, _>>(),
        ),
        other => hide_all(other),
    }
}

/// `run` arguments that match the published schema: `steps` (an array of
/// `{tool: known tool name, arguments?: object}`), `settle_ms` (an integer)
/// and `image` (`none` or `last`), nothing else.
fn well_formed_run(args: &Value) -> bool {
    let Some(map) = args.as_object() else {
        return false;
    };
    let known_keys = map
        .keys()
        .all(|k| ["steps", "settle_ms", "image"].contains(&k.as_str()));
    let settle = map
        .get("settle_ms")
        .is_none_or(|v| v.is_u64() || v.is_i64());
    let image = map
        .get("image")
        .is_none_or(|v| v.as_str().is_some_and(|i| ["none", "last"].contains(&i)));
    let Some(steps) = map.get("steps").and_then(Value::as_array) else {
        return false;
    };
    known_keys
        && settle
        && image
        && steps.iter().all(|step| {
            step.as_object().is_some_and(|step| {
                step.keys().all(|k| k == "tool" || k == "arguments")
                    && step
                        .get("tool")
                        .and_then(Value::as_str)
                        .is_some_and(|t| autogui_protocol::tools::NAMES.contains(&t))
                    && step.get("arguments").is_none_or(Value::is_object)
            })
        })
}

fn redact_inner(tool: &str, args: &Value) -> Value {
    let known = autogui_protocol::tools::NAMES.contains(&tool);
    if !known || TEXT_TOOLS.contains(&tool) {
        return hide_except_selectors(args);
    }
    if tool == "run" && !well_formed_run(args) {
        // Any key or step the schema does not describe may hold text.
        return hide_except_selectors(args);
    }
    let mut logged = cut_all(args);
    match tool {
        // Program arguments may carry tokens: keep only their number.
        "app_launch" => {
            if let (Some(map), Some(list)) = (
                logged.as_object_mut(),
                args.get("args").and_then(Value::as_array),
            ) {
                map.insert("args".into(), json!(format!("[{} args]", list.len())));
            }
        }
        "run" => {
            if let (Some(steps), Some(original)) = (
                logged.get_mut("steps").and_then(Value::as_array_mut),
                args.get("steps").and_then(Value::as_array),
            ) {
                for (step, source) in steps.iter_mut().zip(original) {
                    *step = match (
                        source.get("tool").and_then(Value::as_str),
                        source.get("arguments"),
                    ) {
                        (Some(name), Some(arguments)) => {
                            json!({"tool": cut_str(name), "arguments": redact_inner(name, arguments)})
                        }
                        // A malformed step may hold text under any key.
                        _ => hide_all(source),
                    };
                }
            }
        }
        _ => {}
    }
    logged
}

/// MCP arguments as they are logged.
pub(crate) fn redact_tool_args(tool: &str, args: &Value) -> Value {
    let logged = redact_inner(tool, args);
    let size = serde_json::to_string(&logged).map_or(usize::MAX, |s| s.len());
    if size > MAX_ARGS_BYTES {
        json!({"truncated_bytes": size})
    } else {
        logged
    }
}

/// CLI arguments as they are logged.
pub(crate) fn redact_cli_args(args: &[String]) -> Vec<String> {
    let Some(command) = args.first().map(String::as_str) else {
        return Vec::new();
    };
    if !CLI_COMMANDS.contains(&command) {
        // A mistyped command may carry text: keep only its shape.
        return vec![cut_str(command), format!("[{} args]", args.len() - 1)];
    }
    let mut logged: Vec<String> = args.iter().map(|a| cut_str(a)).collect();
    if matches!(command, "type" | "paste") {
        for (slot, original) in logged.iter_mut().zip(args).skip(2) {
            *slot = format!("[{} chars]", original.chars().count());
        }
    }
    if command == "ui" && args.get(1).is_some_and(|a| a == "set-value") {
        let mut redact_next = false;
        for (slot, original) in logged.iter_mut().zip(args) {
            if redact_next || original.starts_with("--text=") {
                *slot = format!("[{} chars]", original.chars().count());
            }
            redact_next = original == "--text";
        }
    }
    logged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_and_pasted_text_is_never_logged() {
        for tool in TEXT_TOOLS {
            let logged = redact_tool_args(tool, &json!({"target":"w1-0","text":"hunter2 密碼"}));
            assert_eq!(logged["text"], "[10 chars]", "{tool}");
            assert_eq!(logged["target"], "w1-0");
        }
        // Search text is not typed into anything and stays readable.
        let logged = redact_tool_args("ui_wait", &json!({"text":"Saved"}));
        assert_eq!(logged["text"], "Saved");
    }

    #[test]
    fn malformed_calls_never_leak_text() {
        // Misnamed tool carrying text.
        let logged = redact_tool_args("type", &json!({"target":"w1-0","text":"secret"}));
        assert_eq!(logged["text"], "[6 chars]");
        assert_eq!(logged["target"], "w1-0");
        // Text under the wrong key of a text tool.
        let logged = redact_tool_args("ui_set_value", &json!({"name":"Pwd","value":"hunter2"}));
        assert_eq!(logged["value"], "[7 chars]");
        assert_eq!(logged["name"], "Pwd");
        // Malformed run step.
        let logged = redact_tool_args(
            "run",
            &json!({"steps":[{"name":"type_text","args":{"text":"secret"}}]}),
        );
        assert_eq!(logged["steps"][0]["name"], "[9 chars]");
        assert_eq!(logged["steps"][0]["args"]["text"], "[6 chars]");
        // Nested text inside an otherwise known text tool.
        let logged = redact_tool_args("paste_text", &json!({"extra":{"deep":["abc"]}}));
        assert_eq!(logged["extra"]["deep"][0], "[3 chars]");
    }

    #[test]
    fn malformed_run_hides_everything_but_selectors() {
        // steps is not an array.
        let logged = redact_tool_args("run", &json!({"steps":"type secret now"}));
        assert_eq!(logged["steps"], "[15 chars]");
        // Extra key on run, with a well-formed step.
        let logged = redact_tool_args(
            "run",
            &json!({"note":"secret","target":"w1-0","steps":[{"tool":"hotkey","arguments":{"keys":["a"]}}]}),
        );
        assert_eq!(logged["note"], "[6 chars]");
        assert_eq!(logged["target"], "w1-0");
        // Extra key inside a step, and a step whose arguments are not an object.
        let logged = redact_tool_args(
            "run",
            &json!({"steps":[{"tool":"hotkey","arguments":{},"text":"secret"}]}),
        );
        assert_eq!(logged["steps"][0]["text"], "[6 chars]");
        let logged = redact_tool_args(
            "run",
            &json!({"steps":[{"tool":"type_text","arguments":"secret"}]}),
        );
        assert_eq!(logged["steps"][0]["arguments"], "[6 chars]");
        // A well-formed run keeps its readable tool names.
        let logged = redact_tool_args(
            "run",
            &json!({"settle_ms":50,"steps":[{"tool":"hotkey","arguments":{}}]}),
        );
        assert_eq!(logged["steps"][0]["tool"], "hotkey");
    }

    #[test]
    fn run_values_outside_the_schema_are_hidden() {
        let logged = redact_tool_args(
            "run",
            &json!({"image":"hunter2 secret","settle_ms":"pw 123",
                "steps":[{"tool":"secret-as-tool","arguments":{}}]}),
        );
        assert_eq!(logged["image"], "[14 chars]");
        assert_eq!(logged["settle_ms"], "[6 chars]");
        assert_eq!(logged["steps"][0]["tool"], "[14 chars]");
        // Each bad value alone is enough.
        for args in [
            json!({"image":"hunter2","steps":[{"tool":"hotkey","arguments":{}}]}),
            json!({"settle_ms":"pw","steps":[{"tool":"hotkey","arguments":{}}]}),
            json!({"steps":[{"tool":"my-password","arguments":{}}]}),
        ] {
            let text = redact_tool_args("run", &args).to_string();
            assert!(
                !text.contains("hunter2") && !text.contains("pw") && !text.contains("my-password"),
                "{text}"
            );
        }
        let ok = redact_tool_args(
            "run",
            &json!({"image":"last","settle_ms":0,"steps":[{"tool":"hotkey","arguments":{}}]}),
        );
        assert_eq!(ok["image"], "last");
    }

    #[test]
    fn launch_arguments_are_counted_and_big_args_truncated() {
        let logged = redact_tool_args(
            "app_launch",
            &json!({"path":"C:\\a.exe","args":["--token","abc"]}),
        );
        assert_eq!(logged["args"], "[2 args]");
        assert_eq!(logged["path"], "C:\\a.exe");
        let many: Vec<Value> = (0..2000).map(|i| json!(i)).collect();
        let logged = redact_tool_args("windows_list", &json!({"list": many}));
        assert!(logged["truncated_bytes"].as_u64().unwrap() > MAX_ARGS_BYTES as u64);
    }

    #[test]
    fn run_steps_are_redacted_per_tool() {
        let logged = redact_tool_args(
            "run",
            &json!({"steps":[
                {"tool":"type_text","arguments":{"target":"w1-0","text":"secret"}},
                {"tool":"hotkey","arguments":{"target":"w1-0","keys":["ctrl","s"]}}
            ]}),
        );
        assert_eq!(logged["steps"][0]["arguments"]["text"], "[6 chars]");
        assert_eq!(
            logged["steps"][1]["arguments"]["keys"],
            json!(["ctrl", "s"])
        );
    }

    #[test]
    fn long_strings_are_cut() {
        let long = "x".repeat(MAX_STRING + 50);
        let logged = redact_tool_args("windows_list", &json!({"title": long}));
        let title = logged["title"].as_str().unwrap();
        assert_eq!(title.chars().count(), MAX_STRING + 1);
        assert!(title.ends_with('…'));
    }

    #[test]
    fn cli_text_is_redacted() {
        let args = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            redact_cli_args(&args(&["type", "Notepad", "secret"])),
            args(&["type", "Notepad", "[6 chars]"])
        );
        assert_eq!(
            redact_cli_args(&args(&["paste", "Notepad", "多語言"])),
            args(&["paste", "Notepad", "[3 chars]"])
        );
        assert_eq!(
            redact_cli_args(&args(&[
                "ui",
                "set-value",
                "App",
                "--name",
                "Pwd",
                "--text",
                "abc"
            ])),
            args(&[
                "ui",
                "set-value",
                "App",
                "--name",
                "Pwd",
                "--text",
                "[3 chars]"
            ])
        );
        assert_eq!(
            redact_cli_args(&args(&["click", "Notepad", "ok.png"])),
            args(&["click", "Notepad", "ok.png"])
        );
        assert_eq!(
            redact_cli_args(&args(&["tpye", "Notepad", "secret"])),
            args(&["tpye", "[2 args]"])
        );
        assert_eq!(
            redact_cli_args(&args(&["ui", "set-value", "App", "--text=abc"])),
            args(&["ui", "set-value", "App", "[10 chars]"])
        );
    }
}
