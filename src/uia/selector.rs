//! Element selectors: matching, resolution limits and pattern checks.

use crate::error::{Error, Result};

use super::{
    HARD_MAX_NODES, NameMatch, PATTERN_EXPAND, PATTERN_INVOKE, PATTERN_SELECT, PATTERN_TOGGLE,
    PATTERN_VALUE, RESOLVE_WALK_NODES, UiAction, UiNode, UiSelector,
};

pub(super) fn fold(text: &str) -> String {
    text.to_lowercase()
}

/// Role names compare case-insensitively, ignoring spaces and underscores
/// (`menu item` == `MenuItem`).
pub(crate) fn role_eq(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        s.chars()
            .filter(|c| *c != ' ' && *c != '_')
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    norm(a) == norm(b)
}

fn name_matches(node: &UiNode, name: &str, how: NameMatch) -> bool {
    let (have, want) = (fold(&node.name), fold(name));
    match how {
        NameMatch::Exact => have == want,
        NameMatch::Contains => have.contains(&want),
    }
}

fn matches(node: &UiNode, selector: &UiSelector) -> bool {
    selector.index.is_none_or(|i| node.index == i)
        && selector
            .runtime_id
            .as_deref()
            .is_none_or(|id| !id.is_empty() && node.runtime_id == id)
        && selector
            .name
            .as_deref()
            .is_none_or(|name| name_matches(node, name, selector.name_match))
        && selector
            .role
            .as_deref()
            .is_none_or(|role| role_eq(&node.role, role))
        && selector
            .automation_id
            .as_deref()
            .is_none_or(|id| fold(&node.automation_id) == fold(id))
}

pub(crate) fn validate_selector(selector: &UiSelector) -> Result<()> {
    if selector.index.is_none()
        && selector.name.is_none()
        && selector.role.is_none()
        && selector.automation_id.is_none()
        && selector.runtime_id.is_none()
    {
        return Err(Error::InvalidArgument(
            "selector needs an index, name, role or automation_id",
        ));
    }
    Ok(())
}

/// Position in `nodes` of the single node matching `selector`.
pub(crate) fn select(nodes: &[UiNode], selector: &UiSelector) -> Result<usize> {
    validate_selector(selector)?;
    let found: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| matches(node, selector))
        .map(|(i, _)| i)
        .collect();
    match found.as_slice() {
        [] => Err(Error::ElementNotFound),
        [only] => Ok(*only),
        many => {
            if let (NameMatch::Contains, Some(name)) =
                (selector.name_match, selector.name.as_deref())
            {
                let exact: Vec<usize> = many
                    .iter()
                    .copied()
                    .filter(|&i| name_matches(&nodes[i], name, NameMatch::Exact))
                    .collect();
                if let [only] = exact.as_slice() {
                    return Ok(*only);
                }
            }
            Err(Error::AmbiguousElement(many.len()))
        }
    }
}

/// Nodes to visit to resolve `selector`. Breadth-first indexes do not depend
/// on the limits, so an index only needs `index + 1` nodes.
pub(crate) fn resolve_limit(selector: &UiSelector) -> usize {
    selector
        .index
        .map(|i| i.saturating_add(1).min(HARD_MAX_NODES))
        .unwrap_or(RESOLVE_WALK_NODES)
}

/// Rejects an action whose pattern the element does not report.
pub(crate) fn require_pattern(node: &UiNode, action: UiAction) -> Result<()> {
    if !node.enabled {
        return Err(Error::InvalidArgument("element is disabled"));
    }
    let (pattern, message) = match action {
        UiAction::Invoke => (PATTERN_INVOKE, "element does not support InvokePattern"),
        UiAction::Toggle => (PATTERN_TOGGLE, "element does not support TogglePattern"),
        UiAction::Select => (
            PATTERN_SELECT,
            "element does not support SelectionItemPattern",
        ),
        UiAction::Expand | UiAction::Collapse => (
            PATTERN_EXPAND,
            "element does not support ExpandCollapsePattern",
        ),
        UiAction::Focus => return Ok(()),
    };
    if node.patterns.iter().any(|p| p == pattern) {
        Ok(())
    } else {
        Err(Error::InvalidArgument(message))
    }
}

/// Rejects set_value on elements without a usable ValuePattern.
pub(crate) fn require_value(node: &UiNode) -> Result<()> {
    if !node.patterns.iter().any(|p| p == PATTERN_VALUE) {
        return Err(Error::InvalidArgument("element has no ValuePattern"));
    }
    if !node.enabled {
        return Err(Error::InvalidArgument("element is disabled"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uia::testing::{by_name, node, tree};

    #[test]
    fn select_exact_and_case_insensitive() {
        let nodes = tree();
        assert_eq!(
            select(&nodes, &by_name("save as", NameMatch::Exact)).unwrap(),
            2
        );
        assert_eq!(
            select(&nodes, &by_name("FILE", NameMatch::Exact)).unwrap(),
            3
        );
        assert!(matches!(
            select(&nodes, &by_name("sav", NameMatch::Exact)),
            Err(Error::ElementNotFound)
        ));
    }

    #[test]
    fn select_contains_prefers_a_single_exact_name() {
        let nodes = tree();
        // "save" is contained in "Save" and "Save As"; only "Save" is exact.
        assert_eq!(
            select(&nodes, &by_name("save", NameMatch::Contains)).unwrap(),
            1
        );
        assert_eq!(
            select(&nodes, &by_name("EDIT", NameMatch::Contains)).unwrap(),
            4
        );
        // "sav" is in both and exact in neither.
        assert!(matches!(
            select(&nodes, &by_name("sav", NameMatch::Contains)),
            Err(Error::AmbiguousElement(2))
        ));
    }

    #[test]
    fn select_by_role_automation_id_and_index() {
        let nodes = tree();
        let open = by_name("open", NameMatch::Exact);
        assert!(matches!(
            select(&nodes, &open),
            Err(Error::AmbiguousElement(2))
        ));
        let open_button = UiSelector {
            role: Some("button".into()),
            ..open.clone()
        };
        assert_eq!(select(&nodes, &open_button).unwrap(), 5);
        let menu = UiSelector {
            role: Some("menu item".into()),
            ..Default::default()
        };
        assert_eq!(select(&nodes, &menu).unwrap(), 3);
        let id = UiSelector {
            automation_id: Some("saveasbtn".into()),
            ..Default::default()
        };
        assert_eq!(select(&nodes, &id).unwrap(), 2);
        // Index is the walk index, not the slice position.
        let index = UiSelector {
            index: Some(8),
            ..Default::default()
        };
        assert_eq!(select(&nodes, &index).unwrap(), 6);
        // Index plus fields verifies the element is still the same.
        let stale = UiSelector {
            index: Some(8),
            role: Some("Button".into()),
            ..Default::default()
        };
        assert!(matches!(
            select(&nodes, &stale),
            Err(Error::ElementNotFound)
        ));
        let missing = UiSelector {
            index: Some(5),
            ..Default::default()
        };
        assert!(matches!(
            select(&nodes, &missing),
            Err(Error::ElementNotFound)
        ));
        let buttons = UiSelector {
            role: Some("Button".into()),
            ..Default::default()
        };
        assert!(matches!(
            select(&nodes, &buttons),
            Err(Error::AmbiguousElement(3))
        ));
    }

    #[test]
    fn pinned_fields_reject_reused_controls_even_with_an_empty_automation_id() {
        let mut original = node(7, 2, "Button", "Save", "");
        for has_id in [true, false] {
            if !has_id {
                original.runtime_id.clear();
            }
            let pin = UiSelector {
                index: (!has_id).then_some(7),
                name: Some(original.name.clone()),
                name_match: NameMatch::Exact,
                role: Some(original.role.clone()),
                automation_id: Some(String::new()),
                runtime_id: has_id.then(|| original.runtime_id.clone()),
            };
            assert_eq!(select(std::slice::from_ref(&original), &pin).unwrap(), 0);
            for changed in [
                UiNode {
                    name: "Save As".into(),
                    ..original.clone()
                },
                UiNode {
                    role: "Edit".into(),
                    ..original.clone()
                },
                UiNode {
                    automation_id: "new".into(),
                    ..original.clone()
                },
            ] {
                assert!(matches!(
                    select(&[changed], &pin),
                    Err(Error::ElementNotFound)
                ));
            }
        }
    }

    #[test]
    fn runtime_id_pins_against_look_alike_siblings() {
        let mut nodes = tree();
        // A look-alike "Save" button now sits at the old index 1; the
        // original moved to index 9.
        let mut moved = nodes[1].clone();
        moved.index = 9;
        nodes[1].runtime_id = vec![42, 77];
        nodes.push(moved);
        let pinned = UiSelector {
            runtime_id: Some(vec![42, 1]),
            ..Default::default()
        };
        assert_eq!(select(&nodes, &pinned).unwrap(), nodes.len() - 1);
        let gone = UiSelector {
            runtime_id: Some(vec![42, 1234]),
            ..Default::default()
        };
        assert!(matches!(select(&nodes, &gone), Err(Error::ElementNotFound)));
        // An empty RuntimeId never matches (fallback selectors omit it).
        let empty = UiSelector {
            runtime_id: Some(Vec::new()),
            ..Default::default()
        };
        nodes[0].runtime_id.clear();
        assert!(matches!(
            select(&nodes, &empty),
            Err(Error::ElementNotFound)
        ));
    }

    #[test]
    fn empty_selector_is_invalid() {
        assert!(matches!(
            select(&tree(), &UiSelector::default()),
            Err(Error::InvalidArgument(_))
        ));
        assert!(matches!(
            select(&[], &by_name("x", NameMatch::Contains)),
            Err(Error::ElementNotFound)
        ));
    }

    #[test]
    fn resolve_limits() {
        assert_eq!(
            resolve_limit(&UiSelector {
                index: Some(9),
                ..Default::default()
            }),
            10
        );
        assert_eq!(
            resolve_limit(&by_name("x", NameMatch::Exact)),
            RESOLVE_WALK_NODES
        );
        assert_eq!(
            resolve_limit(&UiSelector {
                index: Some(usize::MAX),
                ..Default::default()
            }),
            HARD_MAX_NODES
        );
    }

    #[test]
    fn roles_and_pattern_requirements() {
        let mut n = node(1, 1, "Button", "OK", "");
        assert!(require_pattern(&n, UiAction::Invoke).is_ok());
        assert!(require_pattern(&n, UiAction::Focus).is_ok());
        assert!(matches!(
            require_pattern(&n, UiAction::Toggle),
            Err(Error::InvalidArgument(
                "element does not support TogglePattern"
            ))
        ));
        assert!(matches!(
            require_value(&n),
            Err(Error::InvalidArgument("element has no ValuePattern"))
        ));
        n.enabled = false;
        assert!(matches!(
            require_pattern(&n, UiAction::Invoke),
            Err(Error::InvalidArgument("element is disabled"))
        ));
        n.patterns.push(PATTERN_VALUE.into());
        assert!(matches!(
            require_value(&n),
            Err(Error::InvalidArgument("element is disabled"))
        ));
    }
}
