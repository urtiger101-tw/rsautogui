//! Test helpers shared by the `uia` child test modules.

use crate::types::Rect;

use super::{NameMatch, PATTERN_INVOKE, UiNode, UiSelector};

pub(super) fn node(index: usize, depth: usize, role: &str, name: &str, id: &str) -> UiNode {
    UiNode {
        index,
        depth,
        role: role.into(),
        name: name.into(),
        automation_id: id.into(),
        rect: Rect::new(10, 20, 80, 24),
        enabled: true,
        focused: false,
        offscreen: false,
        patterns: vec![PATTERN_INVOKE.into()],
        value: None,
        runtime_id: vec![42, index as i32],
    }
}

pub(super) fn tree() -> Vec<UiNode> {
    vec![
        node(0, 0, "Window", "Untitled - Notepad", ""),
        node(1, 1, "Button", "Save", "SaveBtn"),
        node(2, 1, "Button", "Save As", "SaveAsBtn"),
        node(3, 1, "MenuItem", "File", "FileMenu"),
        node(4, 2, "Edit", "Text editor", "Editor"),
        node(7, 2, "Button", "Open", ""),
        node(8, 2, "Text", "Open", ""),
    ]
}

pub(super) fn by_name(name: &str, how: NameMatch) -> UiSelector {
    UiSelector {
        name: Some(name.into()),
        name_match: how,
        ..Default::default()
    }
}
