//! Text rendering of snapshots and element text helpers.

use super::{HARD_MAX_DEPTH, MAX_VALUE_CHARS, UiSnapshot};

impl UiSnapshot {
    /// One compact, indented line per node, e.g.
    /// `[12] Button "Save" id=SaveBtn (10,20,80,24) [invoke] disabled`,
    /// plus a final note when the snapshot was truncated.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for node in &self.nodes {
            out.push_str(&"  ".repeat(node.depth.min(HARD_MAX_DEPTH)));
            out.push_str(&format!("[{}] {}", node.index, node.role));
            if !node.name.is_empty() {
                out.push_str(&format!(" \"{}\"", clip(&node.name, 80)));
            }
            if !node.automation_id.is_empty() {
                out.push_str(&format!(" id={}", clip(&node.automation_id, 60)));
            }
            if let Some(value) = &node.value {
                out.push_str(&format!(" value=\"{}\"", clip(value, 60)));
            }
            let r = node.rect;
            out.push_str(&format!(" ({},{},{},{})", r.left, r.top, r.width, r.height));
            if !node.patterns.is_empty() {
                out.push_str(&format!(" [{}]", node.patterns.join(",")));
            }
            if !node.enabled {
                out.push_str(" disabled");
            }
            if node.focused {
                out.push_str(" focused");
            }
            if node.offscreen {
                out.push_str(" offscreen");
            }
            out.push('\n');
        }
        if self.truncated {
            out.push_str(&format!(
                "... truncated after {} nodes; narrow with query/role or raise max_nodes\n",
                self.nodes.len()
            ));
        }
        out
    }
}

/// Single-line, length-limited display text with quotes escaped.
pub(crate) fn clip(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (count, ch) in text.chars().enumerate() {
        if count == max_chars {
            out.push('…');
            break;
        }
        match ch {
            '\r' | '\n' | '\t' => out.push(' '),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// The first `max_chars` characters of `text`.
pub(crate) fn cap(text: String, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => text[..end].to_owned(),
        None => text,
    }
}

/// The value a node may expose: never a password, and at most
/// [`MAX_VALUE_CHARS`] characters.
pub(crate) fn visible_value(is_password: bool, raw: Option<String>) -> Option<String> {
    if is_password {
        return None;
    }
    raw.map(|value| cap(value, MAX_VALUE_CHARS))
}

/// Human-friendly name of a `UIA_*ControlTypeId`.
pub(crate) fn role_name(control_type: i32) -> &'static str {
    const NAMES: [&str; 41] = [
        "Button",
        "Calendar",
        "CheckBox",
        "ComboBox",
        "Edit",
        "Hyperlink",
        "Image",
        "ListItem",
        "List",
        "Menu",
        "MenuBar",
        "MenuItem",
        "ProgressBar",
        "RadioButton",
        "ScrollBar",
        "Slider",
        "Spinner",
        "StatusBar",
        "Tab",
        "TabItem",
        "Text",
        "ToolBar",
        "ToolTip",
        "Tree",
        "TreeItem",
        "Custom",
        "Group",
        "Thumb",
        "DataGrid",
        "DataItem",
        "Document",
        "SplitButton",
        "Window",
        "Pane",
        "Header",
        "HeaderItem",
        "Table",
        "TitleBar",
        "Separator",
        "SemanticZoom",
        "AppBar",
    ];
    control_type
        .checked_sub(50000)
        .and_then(|i| usize::try_from(i).ok())
        .and_then(|i| NAMES.get(i).copied())
        .unwrap_or("Unknown")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uia::testing::node;
    use crate::uia::{PATTERN_FOCUS, PATTERN_VALUE};

    #[test]
    fn to_text_renders_one_line_per_node() {
        let mut save = node(12, 2, "Button", "Save", "SaveBtn");
        save.enabled = false;
        let mut edit = node(13, 3, "Edit", "Body \"quoted\"\nline", "");
        edit.patterns = vec![PATTERN_VALUE.into(), PATTERN_FOCUS.into()];
        edit.value = Some("hello".into());
        edit.focused = true;
        edit.offscreen = true;
        let snapshot = UiSnapshot {
            nodes: vec![save, edit],
            truncated: false,
        };
        assert_eq!(
            snapshot.to_text(),
            "    [12] Button \"Save\" id=SaveBtn (10,20,80,24) [invoke] disabled\n\
             \x20     [13] Edit \"Body \\\"quoted\\\" line\" value=\"hello\" (10,20,80,24) [value,focus] focused offscreen\n"
        );
    }

    #[test]
    fn to_text_notes_truncation_and_clips_long_text() {
        let mut long = node(0, 0, "Document", &"x".repeat(200), "");
        long.patterns.clear();
        let text = UiSnapshot {
            nodes: vec![long],
            truncated: true,
        }
        .to_text();
        let first = text.lines().next().unwrap();
        assert!(first.starts_with(&format!("[0] Document \"{}…\"", "x".repeat(80))));
        assert!(first.ends_with("(10,20,80,24)"));
        assert!(
            text.ends_with(
                "... truncated after 1 nodes; narrow with query/role or raise max_nodes\n"
            )
        );
        assert_eq!(UiSnapshot::default().to_text(), "");
    }

    #[test]
    fn password_values_are_never_visible() {
        assert_eq!(visible_value(true, Some("hunter2".into())), None);
        assert_eq!(
            visible_value(false, Some("abc".into())).as_deref(),
            Some("abc")
        );
        assert_eq!(visible_value(false, None), None);
        let long = visible_value(false, Some("é".repeat(MAX_VALUE_CHARS + 5))).unwrap();
        assert_eq!(long.chars().count(), MAX_VALUE_CHARS);
    }

    #[test]
    fn role_names() {
        assert_eq!(role_name(50000), "Button");
        assert_eq!(role_name(50004), "Edit");
        assert_eq!(role_name(50011), "MenuItem");
        assert_eq!(role_name(50032), "Window");
        assert_eq!(role_name(50040), "AppBar");
        assert_eq!(role_name(50041), "Unknown");
        assert_eq!(role_name(0), "Unknown");
        assert_eq!(role_name(i32::MIN), "Unknown");
    }

    #[test]
    fn clip_and_cap() {
        assert_eq!(clip("a\tb\\c\u{7}", 10), "a b\\\\c");
        assert_eq!(clip("abcdef", 3), "abc…");
        assert_eq!(cap("abcdef".into(), 3), "abc");
        assert_eq!(cap("ab".into(), 3), "ab");
    }
}
