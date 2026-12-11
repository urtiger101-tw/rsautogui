//! Element refs and selector choices for the UI Automation tools.
use crate::commands::ui as command;
use crate::mcp::session::Session;
use autogui::{Error, Result, UiAutomation, UiNode, UiSelector, UiSnapshot};
use std::collections::HashMap;

/// Per-connection UI Automation state.
#[derive(Default)]
pub(in crate::mcp) struct UiState {
    pub(super) automation: Option<UiAutomation>,
    generation: u64,
    refs: Option<Refs>,
}

/// Element refs issued by the latest ui_snapshot.
struct Refs {
    generation: u64,
    target: String,
    /// Walk index -> selector pinned to that element's role, name and id.
    nodes: HashMap<usize, UiSelector>,
}

/// A selector as the caller gave it: an element ref or plain fields.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Choice {
    Ref(u64, usize),
    Fields(UiSelector),
}

impl UiState {
    /// The selector for `choice` on `target`; refs must come from the latest
    /// snapshot of the same target.
    pub(super) fn selector(&self, target: &str, choice: Choice) -> Result<UiSelector> {
        match choice {
            Choice::Fields(selector) => Ok(selector),
            Choice::Ref(generation, index) => self
                .refs
                .as_ref()
                .filter(|refs| refs.generation == generation && refs.target == target)
                .and_then(|refs| refs.nodes.get(&index))
                .cloned()
                .ok_or(Error::ElementNotFound),
        }
    }

    /// The current ref for `node`, if the latest snapshot issued one for the
    /// same element.
    pub(super) fn element_ref(&self, target: &str, node: &UiNode) -> Option<String> {
        let refs = self.refs.as_ref()?;
        (refs.target == target && refs.nodes.get(&node.index) == Some(&command::pin(node)))
            .then(|| element_ref(refs.generation, node.index))
    }
}

pub(super) fn element_ref(generation: u64, index: usize) -> String {
    format!("e{generation}-{index}")
}

/// Parses `e{generation}-{index}` (decimal digits only).
fn parse_ref(element: &str) -> Result<(u64, usize)> {
    const BAD: Error = Error::InvalidArgument(
        "element must be an e<generation>-<index> ref from the latest ui_snapshot",
    );
    let digits = |s: &str| !s.is_empty() && s.len() <= 19 && s.bytes().all(|b| b.is_ascii_digit());
    let (generation, index) = element
        .strip_prefix('e')
        .and_then(|rest| rest.split_once('-'))
        .ok_or(BAD)?;
    if !digits(generation) || !digits(index) {
        return Err(BAD);
    }
    Ok((
        generation.parse().map_err(|_| BAD)?,
        index.parse().map_err(|_| BAD)?,
    ))
}

pub(super) fn choice(
    element: Option<String>,
    name: Option<String>,
    name_match: Option<String>,
    role: Option<String>,
    automation_id: Option<String>,
) -> Result<Choice> {
    let exact = match name_match.as_deref() {
        None | Some("contains") => false,
        Some("exact") => true,
        Some(_) => return Err(Error::InvalidArgument("name_match must be exact|contains")),
    };
    match element {
        Some(element) => {
            if name.is_some() || name_match.is_some() || role.is_some() || automation_id.is_some() {
                return Err(Error::InvalidArgument(
                    "use element or name/role/automation_id, not both",
                ));
            }
            let (generation, index) = parse_ref(&element)?;
            Ok(Choice::Ref(generation, index))
        }
        None => Ok(Choice::Fields(command::selector(
            name,
            exact,
            role,
            automation_id,
        )?)),
    }
}

/// Prefixes each node line's `[index]` with the ref prefix: `[e3-12]`.
pub(super) fn with_refs(tree: &str, generation: u64) -> String {
    let mut out = String::with_capacity(tree.len() + tree.len() / 8);
    for line in tree.lines() {
        let body = line.trim_start_matches(' ');
        let indent = &line[..line.len() - body.len()];
        match body.strip_prefix('[') {
            Some(rest) if rest.starts_with(|c: char| c.is_ascii_digit()) => {
                out.push_str(indent);
                out.push_str(&format!("[e{generation}-"));
                out.push_str(rest);
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// Starts a new ref generation for `target` from `snapshot`: older refs stop
/// resolving. Shared by `ui_snapshot` and marked captures.
pub(in crate::mcp) fn issue_refs(
    session: &mut Session,
    target: &str,
    snapshot: &UiSnapshot,
) -> Result<u64> {
    let generation = session
        .ui
        .generation
        .checked_add(1)
        .ok_or(Error::InvalidArgument("restart session"))?;
    session.ui.generation = generation;
    session.ui.refs = Some(Refs {
        generation,
        target: target.to_string(),
        nodes: snapshot
            .nodes
            .iter()
            .map(|node| (node.index, command::pin(node)))
            .collect(),
    });
    Ok(generation)
}

/// The element ref text for walk `index` of generation `generation`.
pub(in crate::mcp) fn ref_text(generation: u64, index: usize) -> String {
    element_ref(generation, index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::errors::report;
    use autogui::NameMatch;

    #[test]
    fn issue_refs_bumps_generation_and_replaces_refs() {
        let node = |index| UiNode {
            index,
            depth: 1,
            role: "Button".into(),
            name: "OK".into(),
            automation_id: String::new(),
            rect: autogui::Rect::new(0, 0, 10, 10),
            enabled: true,
            focused: false,
            offscreen: false,
            patterns: vec!["invoke".into()],
            value: None,
            runtime_id: Vec::new(),
        };
        let mut session = Session::default();
        let first = UiSnapshot {
            nodes: vec![node(3)],
            truncated: false,
        };
        assert_eq!(issue_refs(&mut session, "w1-0", &first).unwrap(), 1);
        assert!(session.ui.selector("w1-0", Choice::Ref(1, 3)).is_ok());
        let second = UiSnapshot {
            nodes: vec![node(5)],
            truncated: false,
        };
        assert_eq!(issue_refs(&mut session, "w1-0", &second).unwrap(), 2);
        assert_eq!(ref_text(2, 5), "e2-5");
        assert!(session.ui.selector("w1-0", Choice::Ref(1, 3)).is_err());
        assert!(session.ui.selector("w1-0", Choice::Ref(2, 3)).is_err());
        assert!(session.ui.selector("w1-0", Choice::Ref(2, 5)).is_ok());
    }

    #[test]
    fn element_refs_parse_strictly() {
        assert_eq!(parse_ref("e3-12").unwrap(), (3, 12));
        assert_eq!(parse_ref("e0-0").unwrap(), (0, 0));
        for bad in [
            "",
            "e3",
            "x3-1",
            "e-1",
            "e3-",
            "e3-1-2",
            "e+3-1",
            "e3-+1",
            "E3-1",
            " e3-1",
            "e99999999999999999999-1",
        ] {
            assert!(
                matches!(parse_ref(bad), Err(Error::InvalidArgument(_))),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn stale_or_foreign_refs_are_element_not_found() {
        let pinned = UiSelector {
            index: Some(4),
            name: Some("Save".into()),
            name_match: NameMatch::Exact,
            role: Some("Button".into()),
            automation_id: None,
            runtime_id: None,
        };
        let state = UiState {
            automation: None,
            generation: 2,
            refs: Some(Refs {
                generation: 2,
                target: "w1-0".into(),
                nodes: HashMap::from([(4, pinned.clone())]),
            }),
        };
        assert_eq!(state.selector("w1-0", Choice::Ref(2, 4)).unwrap(), pinned);
        for (target, generation, index) in [
            ("w1-0", 1, 4),
            ("w1-0", 3, 4),
            ("w1-1", 2, 4),
            ("w1-0", 2, 5),
        ] {
            assert!(matches!(
                state.selector(target, Choice::Ref(generation, index)),
                Err(Error::ElementNotFound)
            ));
        }
        assert!(matches!(
            UiState::default().selector("w1-0", Choice::Ref(1, 0)),
            Err(Error::ElementNotFound)
        ));
        let fields = UiSelector {
            role: Some("Edit".into()),
            ..Default::default()
        };
        assert_eq!(
            UiState::default()
                .selector("w9-9", Choice::Fields(fields.clone()))
                .unwrap(),
            fields
        );
        assert_eq!(
            report(&Error::ElementNotFound).code.as_str(),
            "element_not_found"
        );
    }

    #[test]
    fn element_ref_is_issued_only_for_the_same_element() {
        let mut node = autogui::UiNode {
            index: 4,
            depth: 1,
            role: "Button".into(),
            name: "Save".into(),
            automation_id: String::new(),
            rect: autogui::Rect::new(0, 0, 1, 1),
            enabled: true,
            focused: false,
            offscreen: false,
            patterns: vec![],
            value: None,
            runtime_id: Vec::new(),
        };
        let state = UiState {
            automation: None,
            generation: 7,
            refs: Some(Refs {
                generation: 7,
                target: "w1-0".into(),
                nodes: HashMap::from([(4, command::pin(&node))]),
            }),
        };
        assert_eq!(state.element_ref("w1-0", &node).as_deref(), Some("e7-4"));
        assert_eq!(state.element_ref("w2-0", &node), None);
        node.name = "Save As".into();
        assert_eq!(state.element_ref("w1-0", &node), None);
    }

    #[test]
    fn choice_validation() {
        let fields = |name: Option<&str>, name_match: Option<&str>| {
            choice(
                None,
                name.map(Into::into),
                name_match.map(Into::into),
                None,
                None,
            )
        };
        assert!(matches!(fields(None, None), Err(Error::InvalidArgument(_))));
        assert!(matches!(
            fields(Some("x"), Some("regex")),
            Err(Error::InvalidArgument(_))
        ));
        let Choice::Fields(exact) = fields(Some("Save"), Some("exact")).unwrap() else {
            panic!("fields expected");
        };
        assert_eq!(exact.name_match, NameMatch::Exact);
        assert_eq!(
            choice(Some("e1-2".into()), None, None, None, None).unwrap(),
            Choice::Ref(1, 2)
        );
        assert!(matches!(
            choice(Some("e1-2".into()), Some("Save".into()), None, None, None),
            Err(Error::InvalidArgument(_))
        ));
    }

    #[test]
    fn tree_lines_get_ref_prefixes() {
        assert_eq!(
            with_refs(
                "[0] Window \"A\" (0,0,1,1)\n  [3] Button \"[x]\" (0,0,1,1)\n... truncated after 2 nodes\n",
                5
            ),
            "[e5-0] Window \"A\" (0,0,1,1)\n  [e5-3] Button \"[x]\" (0,0,1,1)\n... truncated after 2 nodes\n"
        );
        assert_eq!(with_refs("", 1), "");
    }
}
