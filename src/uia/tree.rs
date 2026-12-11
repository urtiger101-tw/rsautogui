//! Snapshot walk limits, filters and tree (depth-first) ordering.

use crate::error::{Error, Result};

use super::selector::{fold, role_eq};
use super::{
    FILTERED_WALK_NODES, HARD_MAX_DEPTH, HARD_MAX_NODES, UiNode, UiSnapshot, UiSnapshotOptions,
};

pub(crate) fn validate_options(options: &UiSnapshotOptions) -> Result<()> {
    if options.max_nodes == 0 || options.max_nodes > HARD_MAX_NODES {
        return Err(Error::InvalidArgument("max_nodes must be 1..5000"));
    }
    if options.max_depth > HARD_MAX_DEPTH {
        return Err(Error::InvalidArgument("max_depth must be 0..64"));
    }
    Ok(())
}

fn filtered(options: &UiSnapshotOptions) -> bool {
    options.query.as_deref().is_some_and(|q| !q.is_empty())
        || options.role.as_deref().is_some_and(|r| !r.is_empty())
}

/// Nodes to visit for `options`: `max_nodes`, or more when filtering.
pub(crate) fn walk_limit(options: &UiSnapshotOptions) -> usize {
    if filtered(options) {
        options.max_nodes.clamp(FILTERED_WALK_NODES, HARD_MAX_NODES)
    } else {
        options.max_nodes.min(HARD_MAX_NODES)
    }
}

fn query_matches(node: &UiNode, query: &str) -> bool {
    let query = fold(query);
    fold(&node.name).contains(&query) || fold(&node.automation_id).contains(&query)
}

/// Reorders breadth-first `nodes` (position == walk index) depth-first,
/// using each node's parent walk index. Children keep their sibling order.
pub(crate) fn tree_order(nodes: Vec<UiNode>, parents: &[Option<usize>]) -> Vec<UiNode> {
    let count = nodes.len();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut roots = Vec::new();
    for (i, parent) in parents.iter().enumerate().take(count) {
        match parent {
            Some(p) if *p < i => children[*p].push(i),
            _ => roots.push(i),
        }
    }
    // Nodes without a parent entry (should not happen) are kept as roots.
    roots.extend(parents.len()..count);
    let mut order = Vec::with_capacity(count);
    let mut stack: Vec<usize> = roots.into_iter().rev().collect();
    while let Some(i) = stack.pop() {
        order.push(i);
        stack.extend(children[i].iter().rev());
    }
    let mut slots: Vec<Option<UiNode>> = nodes.into_iter().map(Some).collect();
    order
        .into_iter()
        .filter_map(|i| slots.get_mut(i).and_then(Option::take))
        .collect()
}

/// Applies the snapshot filters to walked nodes (which keep their walk
/// index) and the `max_nodes` cap.
pub(crate) fn finish(
    nodes: Vec<UiNode>,
    walk_truncated: bool,
    options: &UiSnapshotOptions,
) -> UiSnapshot {
    let query = options.query.as_deref().filter(|q| !q.is_empty());
    let role = options.role.as_deref().filter(|r| !r.is_empty());
    let mut kept: Vec<UiNode> = nodes
        .into_iter()
        .filter(|node| query.is_none_or(|q| query_matches(node, q)))
        .filter(|node| role.is_none_or(|r| role_eq(&node.role, r)))
        .collect();
    let mut truncated = walk_truncated;
    if kept.len() > options.max_nodes {
        kept.truncate(options.max_nodes);
        truncated = true;
    }
    UiSnapshot {
        nodes: kept,
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uia::testing::{node, tree};

    #[test]
    fn filters_keep_walk_indexes_and_cap() {
        let options = UiSnapshotOptions {
            query: Some("OPEN".into()),
            ..Default::default()
        };
        let snapshot = finish(tree(), false, &options);
        let indexes: Vec<usize> = snapshot.nodes.iter().map(|n| n.index).collect();
        assert_eq!(indexes, [7, 8]);
        assert!(!snapshot.truncated);
        let by_id = finish(
            tree(),
            false,
            &UiSnapshotOptions {
                query: Some("btn".into()),
                role: Some("BUTTON".into()),
                ..Default::default()
            },
        );
        assert_eq!(by_id.nodes.len(), 2);
        let capped = finish(
            tree(),
            false,
            &UiSnapshotOptions {
                max_nodes: 3,
                ..Default::default()
            },
        );
        assert_eq!(capped.nodes.len(), 3);
        assert!(capped.truncated);
        assert!(finish(tree(), true, &UiSnapshotOptions::default()).truncated);
    }

    #[test]
    fn tree_order_is_depth_first_and_keeps_indexes() {
        // 0 -> (1 -> 3, 4), (2 -> 5)
        let nodes: Vec<UiNode> = (0..6)
            .map(|i| node(i, [0, 1, 1, 2, 2, 2][i], "Pane", "", ""))
            .collect();
        let parents = [None, Some(0), Some(0), Some(1), Some(1), Some(2)];
        let order: Vec<usize> = tree_order(nodes.clone(), &parents)
            .iter()
            .map(|n| n.index)
            .collect();
        assert_eq!(order, [0, 1, 3, 4, 2, 5]);
        // Missing or bogus parents never drop nodes.
        let order: Vec<usize> = tree_order(nodes, &[None, Some(0), Some(9)])
            .iter()
            .map(|n| n.index)
            .collect();
        assert_eq!(order, [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn limits() {
        let mut options = UiSnapshotOptions::default();
        assert_eq!(walk_limit(&options), 150);
        options.query = Some(String::new());
        assert_eq!(walk_limit(&options), 150);
        options.role = Some("Button".into());
        assert_eq!(walk_limit(&options), FILTERED_WALK_NODES);
        options.max_nodes = 0;
        assert!(matches!(
            validate_options(&options),
            Err(Error::InvalidArgument(_))
        ));
        options.max_nodes = 10;
        options.max_depth = 65;
        assert!(matches!(
            validate_options(&options),
            Err(Error::InvalidArgument(_))
        ));
    }
}
