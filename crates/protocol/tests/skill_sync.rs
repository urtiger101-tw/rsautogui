//! The shipped Skill must describe every MCP tool the server exposes.

#[test]
fn skill_lists_every_mcp_tool() {
    let skill = include_str!("../../../skills/autogui-control/SKILL.md");
    let missing: Vec<&str> = autogui_protocol::NAMES
        .iter()
        .copied()
        .filter(|name| !skill.contains(&format!("`{name}")))
        .collect();
    assert!(
        missing.is_empty(),
        "skills/autogui-control/SKILL.md does not mention: {missing:?}"
    );
}
