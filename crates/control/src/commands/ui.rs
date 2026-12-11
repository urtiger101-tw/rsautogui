//! `ui` CLI subcommands (SPEC §18) and the UI Automation helpers the MCP
//! tools (`mcp/ui.rs`) share with them.
//!
//! Entry point for the lead to wire into `cli/mod.rs` `run`, next to
//! `window`/`display`:
//!
//! ```ignore
//! if args[0] == "ui" {
//!     return crate::commands::ui::run(&args[1..], json_output());
//! }
//! ```
//!
//! `pub(crate) fn run(args: &[String], json: bool) -> autogui::Result<()>`
//! where `args` excludes the leading `ui`:
//!
//! ```text
//! ui snapshot  <title> [--query Q] [--role R] [--max-nodes N] [--max-depth D]
//! ui click     <title> [--name N] [--exact] [--role R] [--id A]
//!                      [--action auto|invoke|click|toggle|select|expand|collapse|focus]
//! ui set-value <title> [--name N] [--exact] [--role R] [--id A] --text T
//! ui wait      <title> --text T [--role R] [--gone] [--abort-on T]... [--timeout S]
//! ```
use crate::cli::{lang::tr, unique_window};
use autogui::{AutoGui, Error, Rect, Result, UiAutomation, UiNode, UiSelector, UiSnapshotOptions};
use serde_json::{Value, json};
use std::time::Duration;

const USAGE: &str = "ui snapshot|click|set-value|wait <title> [options]; see --help";
/// Poll interval and walk bounds for text waits.
pub(crate) const WAIT_POLL: Duration = Duration::from_millis(200);
pub(crate) const WAIT_NODES: usize = 1000;
pub(crate) const WAIT_DEPTH: usize = 20;
/// Longest wait for one UI Automation request (walk, resolve or action).
pub(crate) const UI_TIMEOUT: Duration = Duration::from_secs(15);
/// Shortest per-poll budget of a text wait, so `timeout: 0` still polls once.
const MIN_POLL_BUDGET: Duration = Duration::from_secs(1);
/// Longest text accepted by set_value.
pub(crate) const MAX_SET_VALUE_CHARS: usize = 20_000;

mod click;
mod wait;

/// Shared with the capture and pointer-proof coverage checks (`mcp/input.rs`).
#[cfg(feature = "agent")]
pub(crate) use click::root_window_at;
pub(crate) use click::{ClickAction, Method, method, parse_action, pin, real_click, selector};
pub(crate) use wait::{WaitSpec, validate_wait, wait};

pub(crate) fn rect_json(rect: Rect) -> Value {
    json!({"left":rect.left,"top":rect.top,"width":rect.width,"height":rect.height})
}

/// A node as JSON; `element` is its session ref, when it has one.
pub(crate) fn node_json(node: &UiNode, element: Option<String>) -> Value {
    json!({
        "element": element,
        "index": node.index,
        "depth": node.depth,
        "role": node.role,
        "name": node.name,
        "automation_id": node.automation_id,
        "rect": rect_json(node.rect),
        "enabled": node.enabled,
        "focused": node.focused,
        "offscreen": node.offscreen,
        "patterns": node.patterns,
        "value": node.value,
    })
}

/// `--flag value` options and `--switch` flags after the title.
#[derive(Default)]
struct Flags {
    values: Vec<(String, String)>,
    switches: Vec<String>,
}

const SWITCHES: [&str; 2] = ["--exact", "--gone"];

impl Flags {
    fn parse(args: &[String]) -> Result<Self> {
        let mut flags = Flags::default();
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            if SWITCHES.contains(&arg.as_str()) {
                flags.switches.push(arg.clone());
            } else if arg.starts_with("--") {
                let value = iter
                    .next()
                    .ok_or(Error::InvalidArgument("ui option is missing its value"))?;
                flags.values.push((arg.clone(), value.clone()));
            } else {
                return Err(Error::InvalidArgument(
                    "unexpected ui argument; quote the title and use --options",
                ));
            }
        }
        Ok(flags)
    }
    fn only(&self, allowed: &[&str]) -> Result<()> {
        let known = |name: &String| allowed.contains(&name.as_str());
        if self.values.iter().all(|(name, _)| known(name)) && self.switches.iter().all(known) {
            Ok(())
        } else {
            Err(Error::InvalidArgument(
                "unknown option for this ui subcommand; see --help",
            ))
        }
    }
    fn get(&self, name: &str) -> Option<String> {
        self.values
            .iter()
            .rev()
            .find(|(flag, _)| flag == name)
            .map(|(_, value)| value.clone())
    }
    fn all(&self, name: &str) -> Vec<String> {
        self.values
            .iter()
            .filter(|(flag, _)| flag == name)
            .map(|(_, value)| value.clone())
            .collect()
    }
    fn has(&self, name: &str) -> bool {
        self.switches.iter().any(|s| s == name)
    }
    fn number(&self, name: &str, default: usize, max: usize) -> Result<usize> {
        match self.get(name) {
            None => Ok(default),
            Some(text) => text
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=max).contains(n))
                .ok_or(Error::InvalidArgument(
                    "--max-nodes must be 1..500 and --max-depth 1..30",
                )),
        }
    }
    fn selector(&self) -> Result<UiSelector> {
        selector(
            self.get("--name"),
            self.has("--exact"),
            self.get("--role"),
            self.get("--id"),
        )
    }
}

enum Request {
    Snapshot(UiSnapshotOptions),
    Click(UiSelector, ClickAction),
    SetValue(UiSelector, String),
    Wait(WaitSpec),
}

fn parse(command: &str, flags: &Flags) -> Result<Request> {
    Ok(match command {
        "snapshot" => {
            flags.only(&["--query", "--role", "--max-nodes", "--max-depth"])?;
            Request::Snapshot(UiSnapshotOptions {
                query: flags.get("--query"),
                role: flags.get("--role"),
                max_nodes: flags.number("--max-nodes", 150, 500)?,
                max_depth: flags.number("--max-depth", 12, 30)?,
            })
        }
        "click" => {
            flags.only(&["--name", "--exact", "--role", "--id", "--action"])?;
            Request::Click(
                flags.selector()?,
                parse_action(flags.get("--action").as_deref())?,
            )
        }
        "set-value" => {
            flags.only(&["--name", "--exact", "--role", "--id", "--text"])?;
            let text = flags
                .get("--text")
                .ok_or(Error::InvalidArgument("set-value needs --text"))?;
            if text.chars().count() > MAX_SET_VALUE_CHARS {
                return Err(Error::InvalidArgument("text exceeds 20000 characters"));
            }
            Request::SetValue(flags.selector()?, text)
        }
        "wait" => {
            flags.only(&["--text", "--role", "--gone", "--abort-on", "--timeout"])?;
            let seconds = match flags.get("--timeout") {
                None => 5.0,
                Some(text) => text
                    .parse::<f64>()
                    .ok()
                    .filter(|s| s.is_finite() && (0.0..=30.0).contains(s))
                    .ok_or(Error::InvalidArgument("timeout must be 0..30 seconds"))?,
            };
            let spec = WaitSpec {
                text: flags
                    .get("--text")
                    .ok_or(Error::InvalidArgument("wait needs --text"))?,
                role: flags.get("--role"),
                present: !flags.has("--gone"),
                abort_on: flags.all("--abort-on"),
                timeout: Duration::from_secs_f64(seconds),
            };
            validate_wait(&spec)?;
            Request::Wait(spec)
        }
        _ => return Err(Error::InvalidArgument(USAGE)),
    })
}

/// `ui <snapshot|click|set-value|wait> <title> [options]`.
pub(crate) fn run(args: &[String], json: bool) -> Result<()> {
    let (command, rest) = args.split_first().ok_or(Error::InvalidArgument(USAGE))?;
    let (title, rest) = rest.split_first().ok_or(Error::InvalidArgument(USAGE))?;
    // Arguments are validated before any window or COM work.
    let request = parse(command, &Flags::parse(rest)?)?;
    if !cfg!(windows) {
        return Err(Error::UnsupportedPlatform);
    }
    let mut gui = AutoGui::new()?;
    gui.settings_mut().pause = Duration::from_millis(25);
    let window = unique_window(&mut gui, title)?;
    let mut ui = UiAutomation::new()?;
    let no_cancel = || Ok(());
    match request {
        Request::Snapshot(options) => {
            let snapshot = ui.snapshot(&window, &options)?;
            if json {
                let nodes: Vec<Value> = snapshot.nodes.iter().map(|n| node_json(n, None)).collect();
                println!(
                    "{}",
                    json!({"action":"ui snapshot","hwnd":window.hwnd(),"nodes":nodes,"truncated":snapshot.truncated,"count":snapshot.nodes.len()})
                );
            } else {
                print!("{}", snapshot.to_text());
            }
        }
        Request::Click(selector, action) => {
            let node = ui.resolve_within(&window, &selector, UI_TIMEOUT, &no_cancel)?;
            let chosen = method(&node, action);
            let (node, point) = match chosen {
                Method::Pattern(action) => {
                    let node =
                        ui.act_within(&window, &pin(&node), action, UI_TIMEOUT, &no_cancel)?;
                    let point = autogui::center(node.rect);
                    (node, point)
                }
                Method::Click => real_click(&mut gui, &mut ui, &window, &node, &no_cancel)?,
            };
            if json {
                println!(
                    "{}",
                    json!({"action":"ui click","method":chosen.name(),"element":node_json(&node, None),"center":{"x":point.x,"y":point.y}})
                );
            } else if !crate::cli::quiet() {
                println!(
                    "{} {} \"{}\" {:?}",
                    chosen.name(),
                    node.role,
                    node.name,
                    node.rect
                );
            }
        }
        Request::SetValue(selector, text) => {
            let node = ui.resolve(&window, &selector)?;
            let readback = ui.set_value(&window, &pin(&node), &text)?;
            let redacted = node.value.is_none();
            let matches = (!redacted).then_some(readback == text);
            if json {
                println!(
                    "{}",
                    json!({"action":"ui set-value","element":node_json(&node, None),"value_matches":matches})
                );
            } else if !crate::cli::quiet() {
                println!(
                    "{}",
                    match matches {
                        Some(true) => tr!("Value set and read back", "已設定值並回讀確認"),
                        Some(false) => tr!(
                            "Value set, but the app reports a different value",
                            "已設定值，但應用程式回報的值不同"
                        ),
                        None => tr!(
                            "Value set (password field; not read back)",
                            "已設定值（密碼欄位，不回讀）"
                        ),
                    }
                );
            }
        }
        Request::Wait(spec) => {
            let outcome = wait(&mut ui, &window, &spec, &no_cancel)?;
            if json {
                println!(
                    "{}",
                    json!({"action":"ui wait","state":outcome.state,"matched":outcome.matched.as_ref().map(|n| node_json(n, None)),"aborted_on":outcome.aborted_on,"elapsed_ms":outcome.elapsed.as_millis() as u64,"truncated":outcome.truncated})
                );
            } else if !crate::cli::quiet() {
                println!(
                    "{} {} ms{}",
                    outcome.state,
                    outcome.elapsed.as_millis(),
                    outcome
                        .aborted_on
                        .map(|word| format!(" ({word})"))
                        .unwrap_or_default()
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn cli_arguments_are_validated_before_any_window_work() {
        for bad in [
            &[][..],
            &["snapshot"],
            &["frobnicate", "Notepad"],
            &["snapshot", "Notepad", "--max-nodes", "0"],
            &["snapshot", "Notepad", "--max-depth", "31"],
            &["snapshot", "Notepad", "--name", "x"],
            &["snapshot", "Notepad", "stray"],
            &["click", "Notepad"],
            &["click", "Notepad", "--name"],
            &["click", "Notepad", "--name", "Save", "--action", "press"],
            &["set-value", "Notepad", "--name", "Body"],
            &["wait", "Notepad"],
            &["wait", "Notepad", "--text", "x", "--timeout", "31"],
            &["wait", "Notepad", "--text", "x", "--timeout", "NaN"],
        ] {
            assert!(
                matches!(run(&args(bad), false), Err(Error::InvalidArgument(_))),
                "{bad:?}"
            );
        }
        let flags = Flags::parse(&args(&["--abort-on", "a", "--gone", "--abort-on", "b"])).unwrap();
        assert_eq!(flags.all("--abort-on"), ["a", "b"]);
        assert!(flags.has("--gone"));
        assert!(matches!(
            parse(
                "wait",
                &Flags::parse(&args(&["--text", "x", "--gone"])).unwrap()
            ),
            Ok(Request::Wait(WaitSpec { present: false, .. }))
        ));
    }
}
