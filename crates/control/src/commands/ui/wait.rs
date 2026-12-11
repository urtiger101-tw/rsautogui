//! Text waits over UI Automation snapshots.
use super::{MIN_POLL_BUDGET, WAIT_DEPTH, WAIT_NODES, WAIT_POLL};
use autogui::{Error, Result, UiAutomation, UiNode, UiSnapshotOptions, Window};
use std::time::{Duration, Instant};

fn has_text(node: &UiNode, needle: &str) -> bool {
    node.name.to_lowercase().contains(needle)
        || node
            .value
            .as_deref()
            .is_some_and(|value| value.to_lowercase().contains(needle))
}

fn role_matches(node: &UiNode, role: &str) -> bool {
    let norm = |s: &str| {
        s.chars()
            .filter(|c| *c != ' ' && *c != '_')
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    norm(&node.role) == norm(role)
}

/// First node whose name or value contains `text` (case-insensitive),
/// optionally with the given role.
pub(crate) fn text_hit<'a>(
    nodes: &'a [UiNode],
    text: &str,
    role: Option<&str>,
) -> Option<&'a UiNode> {
    let needle = text.to_lowercase();
    nodes
        .iter()
        .find(|node| role.is_none_or(|r| role_matches(node, r)) && has_text(node, &needle))
}

/// First `abort_on` string present anywhere in `nodes`, with its node.
pub(crate) fn abort_hit<'a>(
    nodes: &'a [UiNode],
    abort_on: &[String],
) -> Option<(String, &'a UiNode)> {
    abort_on
        .iter()
        .find_map(|word| text_hit(nodes, word, None).map(|node| (word.clone(), node)))
}

pub(crate) struct WaitSpec {
    pub(crate) text: String,
    pub(crate) role: Option<String>,
    /// Wait for presence (true) or absence (false).
    pub(crate) present: bool,
    pub(crate) abort_on: Vec<String>,
    pub(crate) timeout: Duration,
}

pub(crate) struct WaitOutcome {
    /// "present", "absent" or "aborted".
    pub(crate) state: &'static str,
    pub(crate) matched: Option<UiNode>,
    pub(crate) aborted_on: Option<String>,
    pub(crate) elapsed: Duration,
    /// The last walk hit its node limit, so "absent" may miss deep nodes.
    pub(crate) truncated: bool,
}

pub(crate) fn validate_wait(spec: &WaitSpec) -> Result<()> {
    if spec.text.trim().is_empty() || spec.text.chars().count() > 512 {
        return Err(Error::InvalidArgument("text must be 1..512 characters"));
    }
    if spec.role.as_deref().is_some_and(|r| r.trim().is_empty()) {
        return Err(Error::InvalidArgument("role must not be empty"));
    }
    if spec.abort_on.len() > 8
        || spec
            .abort_on
            .iter()
            .any(|a| a.trim().is_empty() || a.chars().count() > 512)
    {
        return Err(Error::InvalidArgument(
            "abort_on takes at most 8 non-empty strings",
        ));
    }
    if spec.timeout > Duration::from_secs(30) {
        return Err(Error::InvalidArgument("timeout must be 0..30 seconds"));
    }
    Ok(())
}

fn timed_out() -> Error {
    Error::Io(std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "timed out waiting for ui text",
    ))
}

/// Sleeps up to `duration` in short slices, checking cancellation.
fn pause(duration: Duration, check: &dyn Fn() -> Result<()>) -> Result<()> {
    let end = Instant::now() + duration;
    loop {
        check()?;
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(Duration::from_millis(25)));
    }
}

/// Polls snapshots every [`WAIT_POLL`] until the text is present/absent, an
/// `abort_on` string appears, or `timeout` passes (`Io(TimedOut)`).
pub(crate) fn wait(
    ui: &mut UiAutomation,
    window: &Window,
    spec: &WaitSpec,
    check: &dyn Fn() -> Result<()>,
) -> Result<WaitOutcome> {
    validate_wait(spec)?;
    let options = UiSnapshotOptions {
        query: None,
        role: None,
        max_nodes: WAIT_NODES,
        max_depth: WAIT_DEPTH,
    };
    let start = Instant::now();
    loop {
        check()?;
        // Each walk gets only the time left (at least MIN_POLL_BUDGET), so
        // a slow app cannot stretch the wait past its timeout.
        let budget = spec
            .timeout
            .saturating_sub(start.elapsed())
            .max(MIN_POLL_BUDGET);
        let snapshot = match ui.snapshot_within(window, &options, budget, check) {
            Ok(snapshot) => snapshot,
            Err(Error::Uia(_)) if start.elapsed() >= spec.timeout => return Err(timed_out()),
            Err(error) => return Err(error),
        };
        let outcome = |state, matched: Option<&UiNode>, aborted_on| WaitOutcome {
            state,
            matched: matched.cloned(),
            aborted_on,
            elapsed: start.elapsed(),
            truncated: snapshot.truncated,
        };
        if let Some((word, node)) = abort_hit(&snapshot.nodes, &spec.abort_on) {
            return Ok(outcome("aborted", Some(node), Some(word)));
        }
        let hit = text_hit(&snapshot.nodes, &spec.text, spec.role.as_deref());
        match (spec.present, hit) {
            (true, Some(node)) => return Ok(outcome("present", Some(node), None)),
            (false, None) => return Ok(outcome("absent", None, None)),
            _ => {}
        }
        let elapsed = start.elapsed();
        if elapsed >= spec.timeout {
            return Err(timed_out());
        }
        pause(WAIT_POLL.min(spec.timeout - elapsed), check)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use autogui::Rect;

    fn node(index: usize, role: &str, name: &str, patterns: &[&str]) -> UiNode {
        UiNode {
            index,
            depth: 1,
            role: role.into(),
            name: name.into(),
            automation_id: String::new(),
            rect: Rect::new(10, 10, 20, 10),
            enabled: true,
            focused: false,
            offscreen: false,
            patterns: patterns.iter().map(|p| p.to_string()).collect(),
            value: None,
            runtime_id: Vec::new(),
        }
    }

    #[test]
    fn text_and_abort_matching() {
        let mut edit = node(3, "Edit", "Body", &["value"]);
        edit.value = Some("Hello World".into());
        let nodes = vec![
            node(1, "Button", "Save", &[]),
            edit,
            node(4, "Text", "Error: disk full", &[]),
        ];
        assert_eq!(text_hit(&nodes, "WORLD", None).map(|n| n.index), Some(3));
        assert_eq!(
            text_hit(&nodes, "save", Some("button")).map(|n| n.index),
            Some(1)
        );
        assert!(text_hit(&nodes, "save", Some("Edit")).is_none());
        let (word, hit) = abort_hit(&nodes, &["missing".into(), "error".into()]).unwrap();
        assert_eq!((word.as_str(), hit.index), ("error", 4));
        assert!(abort_hit(&nodes, &[]).is_none());
    }

    #[test]
    fn wait_validation() {
        let spec = |text: &str, abort: usize, secs: u64| WaitSpec {
            text: text.into(),
            role: None,
            present: true,
            abort_on: vec!["x".into(); abort],
            timeout: Duration::from_secs(secs),
        };
        assert!(validate_wait(&spec("ok", 8, 30)).is_ok());
        assert!(validate_wait(&spec("", 0, 5)).is_err());
        assert!(validate_wait(&spec("ok", 9, 5)).is_err());
        assert!(validate_wait(&spec("ok", 0, 31)).is_err());
    }
}
