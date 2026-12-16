//! Click request, method choice, selector building and the real-click path.
use super::UI_TIMEOUT;
use crate::cli::active;
use autogui::{
    AutoGui, Error, NameMatch, Point, Rect, Result, UiAction, UiAutomation, UiNode, UiSelector,
    Window,
};
use std::time::Duration;

/// What `ui_click` / `ui click` was asked to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClickAction {
    /// A UIA pattern when the element has one, else a real click.
    Auto,
    /// A real mouse click at the element's centre.
    Click,
    Pattern(UiAction),
}

pub(crate) fn parse_action(action: Option<&str>) -> Result<ClickAction> {
    Ok(match action.unwrap_or("auto") {
        "auto" => ClickAction::Auto,
        "click" => ClickAction::Click,
        "invoke" => ClickAction::Pattern(UiAction::Invoke),
        "toggle" => ClickAction::Pattern(UiAction::Toggle),
        "select" => ClickAction::Pattern(UiAction::Select),
        "expand" => ClickAction::Pattern(UiAction::Expand),
        "collapse" => ClickAction::Pattern(UiAction::Collapse),
        "focus" => ClickAction::Pattern(UiAction::Focus),
        _ => {
            return Err(Error::InvalidArgument(
                "action must be auto|invoke|click|toggle|select|expand|collapse|focus",
            ));
        }
    })
}

/// How a click request is carried out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Method {
    Pattern(UiAction),
    Click,
}

impl Method {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Method::Click => "click",
            Method::Pattern(UiAction::Invoke) => "invoke",
            Method::Pattern(UiAction::Toggle) => "toggle",
            Method::Pattern(UiAction::Select) => "select",
            Method::Pattern(UiAction::Expand) => "expand",
            Method::Pattern(UiAction::Collapse) => "collapse",
            Method::Pattern(UiAction::Focus) => "focus",
        }
    }
}

/// Auto prefers Invoke, Toggle, SelectionItem, then Expand; otherwise a click.
pub(crate) fn method(node: &UiNode, action: ClickAction) -> Method {
    match action {
        ClickAction::Click => Method::Click,
        ClickAction::Pattern(action) => Method::Pattern(action),
        ClickAction::Auto => [
            ("invoke", UiAction::Invoke),
            ("toggle", UiAction::Toggle),
            ("select", UiAction::Select),
            ("expand_collapse", UiAction::Expand),
        ]
        .into_iter()
        .find(|(pattern, _)| node.patterns.iter().any(|p| p == pattern))
        .map_or(Method::Click, |(_, action)| Method::Pattern(action)),
    }
}

/// A provider can recycle a RuntimeId for a control with a new purpose.
/// Bind the observed fields too, using the walk index only without an ID.
pub(crate) fn pin(node: &UiNode) -> UiSelector {
    UiSelector {
        index: node.runtime_id.is_empty().then_some(node.index),
        name: Some(node.name.clone()),
        name_match: NameMatch::Exact,
        role: Some(node.role.clone()),
        automation_id: Some(node.automation_id.clone()),
        runtime_id: (!node.runtime_id.is_empty()).then(|| node.runtime_id.clone()),
    }
}

/// Builds a selector from user fields; at least one is required.
pub(crate) fn selector(
    name: Option<String>,
    exact: bool,
    role: Option<String>,
    automation_id: Option<String>,
) -> Result<UiSelector> {
    let clean = |field: Option<String>, what: &'static str| -> Result<Option<String>> {
        match field {
            Some(text) if text.trim().is_empty() => Err(Error::InvalidArgument(what)),
            Some(text) if text.chars().count() > 512 => Err(Error::InvalidArgument(
                "selector fields must be at most 512 characters",
            )),
            other => Ok(other),
        }
    };
    let selector = UiSelector {
        index: None,
        name: clean(name, "name must not be empty")?,
        name_match: if exact {
            NameMatch::Exact
        } else {
            NameMatch::Contains
        },
        role: clean(role, "role must not be empty")?,
        automation_id: clean(automation_id, "automation_id must not be empty")?,
        runtime_id: None,
    };
    if selector.name.is_none() && selector.role.is_none() && selector.automation_id.is_none() {
        return Err(Error::InvalidArgument(
            "give an element ref, name, role or automation_id",
        ));
    }
    Ok(selector)
}

/// Centre of `node` for a real click, if it is enabled, on screen and
/// inside `bounds` (the window's visible part of the primary screen).
pub(crate) fn click_point(node: &UiNode, bounds: Rect) -> Result<Point> {
    if !node.enabled {
        return Err(Error::InvalidArgument("element is disabled"));
    }
    let rect = node.rect;
    if node.offscreen || rect.width <= 0 || rect.height <= 0 {
        return Err(Error::InvalidArgument(
            "element has no on-screen rectangle; use a pattern action or scroll it into view",
        ));
    }
    let point = autogui::center(rect);
    if point.x < bounds.left
        || point.y < bounds.top
        || point.x >= bounds.right()
        || point.y >= bounds.bottom()
    {
        return Err(Error::InvalidArgument(
            "element centre is outside the window's visible part of the primary screen; scroll it into view and retry",
        ));
    }
    Ok(point)
}

/// Refuses a click whose point belongs to another top-level window.
pub(crate) fn require_uncovered(root_at_point: Option<isize>, target: isize) -> Result<()> {
    if root_at_point == Some(target) {
        Ok(())
    } else {
        Err(Error::InvalidArgument(
            "element is covered by another window; retry",
        ))
    }
}

/// Root (top-level) window under a desktop physical-pixel point. Hit
/// testing skips hidden, cloaked and click-through (`WS_EX_LAYERED |
/// WS_EX_TRANSPARENT`) windows such as AutoGui's notice and marker.
#[cfg(windows)]
pub(crate) fn root_window_at(point: Point) -> Option<isize> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, WindowFromPoint};
    // SAFETY: all calls are plain Win32 queries on the calling thread: WindowFromPoint
    // takes a POINT by value, GetAncestor is only called with a non-null HWND, and the
    // thread DPI context is restored (when one was returned) before leaving the block, so
    // no pointers escape and no state outlives the call.
    unsafe {
        // Physical pixels for this call only, like the library's DpiGuard.
        let previous = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hwnd = WindowFromPoint(POINT {
            x: point.x,
            y: point.y,
        });
        let root = if hwnd.is_null() {
            hwnd
        } else {
            GetAncestor(hwnd, GA_ROOT)
        };
        if !previous.is_null() {
            SetThreadDpiAwarenessContext(previous);
        }
        (!root.is_null()).then_some(root as isize)
    }
}

#[cfg(not(windows))]
pub(crate) fn root_window_at(_: Point) -> Option<isize> {
    None
}

/// Activates `window`, re-resolves `node` (activation can move it) and
/// clicks its centre after foreground, primary-screen and hit-test checks.
/// The library click keeps the corner fail-safe.
pub(crate) fn real_click(
    gui: &mut AutoGui,
    ui: &mut UiAutomation,
    window: &Window,
    node: &UiNode,
    check: &dyn Fn() -> Result<()>,
) -> Result<(UiNode, Point)> {
    check()?;
    window.activate()?;
    active(window)?;
    let selector = pin(node);
    // Clip to the primary screen exactly as capture/click_at do.
    let bounds = crate::cli::screen_region(gui, window, None)?;
    // If already aimed, the hit-tested lookup below is the only walk
    // needed after activation. Otherwise resolve before moving as well.
    let cursor = gui.position()?;
    let rect = if click_point(node, bounds).ok() == Some(cursor) {
        node.rect
    } else {
        let updated = ui.resolve_within(window, &selector, UI_TIMEOUT, check)?;
        let point = click_point(&updated, crate::cli::screen_region(gui, window, None)?)?;
        check()?;
        active(window)?;
        require_uncovered(root_window_at(point), window.hwnd())?;
        gui.move_to_xy(point.x, point.y)?;
        updated.rect
    };
    let point = autogui::center(rect);
    let fresh = ui.resolve_at_point_within(window, &selector, Some(point), UI_TIMEOUT, check)?;
    if fresh.rect != rect
        || click_point(&fresh, crate::cli::screen_region(gui, window, None)?)? != point
    {
        return Err(Error::InvalidArgument(
            "element moved; inspect a fresh UI snapshot",
        ));
    }
    gui.click_checked(point, 1, Duration::ZERO, autogui::MouseButton::Left, |_| {
        check()?;
        active(window)?;
        require_uncovered(root_window_at(point), window.hwnd())
    })?;
    Ok((fresh, point))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn auto_prefers_patterns_in_order() {
        let both = node(1, "TreeItem", "x", &["select", "expand_collapse"]);
        assert_eq!(
            method(&both, ClickAction::Auto),
            Method::Pattern(UiAction::Select)
        );
        let button = node(1, "Button", "x", &["toggle", "invoke"]);
        assert_eq!(
            method(&button, ClickAction::Auto),
            Method::Pattern(UiAction::Invoke)
        );
        let combo = node(1, "ComboBox", "x", &["expand_collapse", "value"]);
        assert_eq!(
            method(&combo, ClickAction::Auto),
            Method::Pattern(UiAction::Expand)
        );
        let text = node(1, "Text", "x", &[]);
        assert_eq!(method(&text, ClickAction::Auto), Method::Click);
        assert_eq!(method(&button, ClickAction::Click), Method::Click);
        assert_eq!(
            method(&text, ClickAction::Pattern(UiAction::Focus)),
            Method::Pattern(UiAction::Focus)
        );
        assert_eq!(Method::Pattern(UiAction::Collapse).name(), "collapse");
        assert!(matches!(
            parse_action(Some("press")),
            Err(Error::InvalidArgument(_))
        ));
        assert_eq!(parse_action(None).unwrap(), ClickAction::Auto);
    }

    #[test]
    fn pin_matches_only_the_same_element() {
        let mut n = node(7, "Button", "Save", &[]);
        let pinned = pin(&n);
        assert_eq!(pinned.index, Some(7));
        assert_eq!(pinned.name_match, NameMatch::Exact);
        assert_eq!(pinned.automation_id.as_deref(), Some(""));
        n.automation_id = "SaveBtn".into();
        assert_eq!(pin(&n).automation_id.as_deref(), Some("SaveBtn"));
    }

    #[test]
    fn selector_validation() {
        assert!(matches!(
            selector(None, false, None, None),
            Err(Error::InvalidArgument(_))
        ));
        assert!(matches!(
            selector(Some(" ".into()), false, None, None),
            Err(Error::InvalidArgument("name must not be empty"))
        ));
        assert!(selector(Some("x".repeat(513)), false, None, None).is_err());
        let s = selector(Some("Save".into()), true, Some("Button".into()), None).unwrap();
        assert_eq!(s.name_match, NameMatch::Exact);
        assert_eq!(s.index, None);
    }

    #[test]
    fn covered_points_are_refused() {
        assert!(require_uncovered(Some(42), 42).is_ok());
        for root in [Some(7), None] {
            assert!(matches!(
                require_uncovered(root, 42),
                Err(Error::InvalidArgument(
                    "element is covered by another window; retry"
                ))
            ));
        }
    }

    #[test]
    fn pin_prefers_runtime_id_over_look_alike_fields() {
        let mut n = node(7, "Button", "Save", &[]);
        n.runtime_id = vec![42, 9, 3];
        let pinned = pin(&n);
        assert_eq!(pinned.runtime_id.as_deref(), Some(&[42, 9, 3][..]));
        assert_eq!((pinned.index, pinned.name.as_deref()), (None, Some("Save")));
        // A sibling that looks identical but has another RuntimeId differs.
        let mut twin = n.clone();
        twin.runtime_id = vec![42, 9, 4];
        assert_ne!(pin(&twin), pinned);
        // Reordering is fine, repurposing the control is not.
        let mut renamed = n.clone();
        renamed.index += 1;
        assert_eq!(pin(&renamed), pinned);
        renamed.name = "Save As".into();
        assert_ne!(pin(&renamed), pinned);
    }

    #[test]
    fn click_point_requires_a_visible_enabled_element_inside_the_window() {
        let window = Rect::new(0, 0, 100, 100);
        let mut n = node(1, "Button", "OK", &[]);
        assert_eq!(click_point(&n, window).unwrap(), Point::new(20, 15));
        assert!(click_point(&n, Rect::new(50, 50, 10, 10)).is_err());
        n.offscreen = true;
        assert!(click_point(&n, window).is_err());
        n.offscreen = false;
        n.rect = Rect::new(0, 0, 0, 0);
        assert!(click_point(&n, window).is_err());
        n.rect = Rect::new(10, 10, 20, 10);
        n.enabled = false;
        assert!(matches!(
            click_point(&n, window),
            Err(Error::InvalidArgument("element is disabled"))
        ));
    }
}
