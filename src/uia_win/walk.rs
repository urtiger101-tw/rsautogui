//! Breadth-first control-view walks and pattern actions on the worker.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Accessibility::{
    IUIAutomationElement, IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern,
    IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern, UIA_ExpandCollapsePatternId,
    UIA_InvokePatternId, UIA_IsExpandCollapsePatternAvailablePropertyId,
    UIA_IsInvokePatternAvailablePropertyId, UIA_IsSelectionItemPatternAvailablePropertyId,
    UIA_IsTogglePatternAvailablePropertyId, UIA_IsValuePatternAvailablePropertyId, UIA_PATTERN_ID,
    UIA_RuntimeIdPropertyId, UIA_SelectionItemPatternId, UIA_TogglePatternId,
    UIA_ValueValuePropertyId,
};
use windows::core::Interface;

use crate::error::{Error, Result};
use crate::types::Rect;
use crate::uia::selector::select;
use crate::uia::text::{cap, role_name, visible_value};
use crate::uia::{
    HARD_MAX_DEPTH, MAX_NAME_CHARS, PATTERN_EXPAND, PATTERN_FOCUS, PATTERN_INVOKE, PATTERN_SELECT,
    PATTERN_TOGGLE, PATTERN_VALUE, UiAction, UiNode, UiSelector,
};

use super::Token;
use super::com::{Com, action_error, cached, cached_bool, com_error};

/// A walk stops expanding (and reports truncation) after this long.
const WALK_BUDGET: Duration = Duration::from_secs(8);

/// A top-level HWND match alone cannot detect a sibling covering a button.
/// Only a caption or icon may stand between the hit and the selected control.
pub(super) fn require_hit(
    com: &Com,
    expected: &IUIAutomationElement,
    point: crate::Point,
    token: &Token,
) -> Result<()> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::Accessibility::{UIA_ImageControlTypeId, UIA_TextControlTypeId};

    if token.cancelled() {
        return Err(Error::Uia("request was cancelled".into()));
    }
    // SAFETY: all interfaces are owned by this COM-initialized worker. The
    // point is passed by value and no interface crosses a thread boundary.
    unsafe {
        let mut hit = com
            .automation
            .ElementFromPoint(POINT {
                x: point.x,
                y: point.y,
            })
            .map_err(|e| com_error("ElementFromPoint", &e))?;
        for depth in 0..4 {
            if token.cancelled() {
                return Err(Error::Uia("request was cancelled".into()));
            }
            if com
                .automation
                .CompareElements(expected, &hit)
                .map_err(|e| com_error("CompareElements", &e))?
                .as_bool()
            {
                return Ok(());
            }
            let role = hit
                .CurrentControlType()
                .map_err(|e| com_error("CurrentControlType", &e))?;
            if depth == 3 || (role != UIA_TextControlTypeId && role != UIA_ImageControlTypeId) {
                break;
            }
            let parent = com
                .automation
                .ControlViewWalker()
                .and_then(|walker| walker.GetParentElement(&hit));
            hit = match parent {
                Ok(parent) => parent,
                // A null parent at the root may be returned with S_OK.
                Err(e) if e.code().is_ok() => break,
                Err(e) => return Err(com_error("GetParentElement", &e)),
            };
        }
    }
    Err(Error::InvalidArgument(
        "another element is at the click point; inspect a fresh UI snapshot",
    ))
}

/// Walks for `selector`; a RuntimeId selector stops at its element.
pub(super) fn walk_for(
    com: &Com,
    hwnd: isize,
    limit: usize,
    selector: &UiSelector,
    token: &Token,
) -> Result<Walked> {
    let stop = selector.runtime_id.as_deref().filter(|id| !id.is_empty());
    walk(com, hwnd, limit, HARD_MAX_DEPTH, stop, token)
}

/// The node for a cached element, and whether it is a password field.
fn read_node(element: &IUIAutomationElement, index: usize, depth: usize) -> (UiNode, bool) {
    // SAFETY: All calls are on live cached IUIAutomationElement interfaces from this COM-initialised worker thread; returned
    // BSTRs and VARIANTs are owned and released by their wrappers, and no raw pointers are passed in.
    unsafe {
        let control = element.CachedControlType().map(|c| c.0).unwrap_or(0);
        let name = element
            .CachedName()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let automation_id = element
            .CachedAutomationId()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let r: RECT = element.CachedBoundingRectangle().unwrap_or_default();
        let enabled = element.CachedIsEnabled().is_ok_and(|b| b.as_bool());
        let focused = element.CachedHasKeyboardFocus().is_ok_and(|b| b.as_bool());
        let focusable = element
            .CachedIsKeyboardFocusable()
            .is_ok_and(|b| b.as_bool());
        let offscreen = element.CachedIsOffscreen().is_ok_and(|b| b.as_bool());
        // Fail closed: an unreadable IsPassword counts as a password.
        let password = element.CachedIsPassword().map_or(true, |b| b.as_bool());
        let mut patterns = Vec::new();
        for (property, pattern) in [
            (UIA_IsInvokePatternAvailablePropertyId, PATTERN_INVOKE),
            (UIA_IsTogglePatternAvailablePropertyId, PATTERN_TOGGLE),
            (
                UIA_IsSelectionItemPatternAvailablePropertyId,
                PATTERN_SELECT,
            ),
            (
                UIA_IsExpandCollapsePatternAvailablePropertyId,
                PATTERN_EXPAND,
            ),
            (UIA_IsValuePatternAvailablePropertyId, PATTERN_VALUE),
        ] {
            if cached_bool(element, property) {
                patterns.push(pattern.to_owned());
            }
        }
        if focusable {
            patterns.push(PATTERN_FOCUS.to_owned());
        }
        let raw_value = if patterns.iter().any(|p| p == PATTERN_VALUE) && !password {
            Some(
                cached(element, UIA_ValueValuePropertyId)
                    .and_then(|v| v.string())
                    .unwrap_or_default(),
            )
        } else {
            None
        };
        let runtime_id = cached(element, UIA_RuntimeIdPropertyId)
            .map(|v| v.i32_array())
            .unwrap_or_default();
        let node = UiNode {
            runtime_id,
            index,
            depth,
            role: role_name(control).to_owned(),
            name: cap(name, MAX_NAME_CHARS),
            automation_id: cap(automation_id, MAX_NAME_CHARS),
            rect: Rect::new(
                r.left,
                r.top,
                r.right.saturating_sub(r.left).max(0),
                r.bottom.saturating_sub(r.top).max(0),
            ),
            enabled,
            focused,
            offscreen,
            patterns,
            value: visible_value(password, raw_value),
        };
        (node, password)
    }
}

/// Control-view children of `element`, each with cached properties.
fn children(com: &Com, element: &IUIAutomationElement) -> Result<Vec<IUIAutomationElement>> {
    // SAFETY: `element` and `com.children` are live COM objects on the COM-initialised worker thread; the returned array is
    // owned, and its indices are bounded by its Length before each GetElement call.
    unsafe {
        let updated = element
            .BuildUpdatedCache(&com.children)
            .map_err(|e| com_error("BuildUpdatedCache", &e))?;
        let array = match updated.GetCachedChildren() {
            Ok(array) => array,
            // S_OK with a null array: no children.
            Err(e) if e.code().is_ok() => return Ok(Vec::new()),
            Err(e) => return Err(com_error("GetCachedChildren", &e)),
        };
        let length = array.Length().map_err(|e| com_error("Length", &e))?;
        Ok((0..length)
            .filter_map(|i| array.GetElement(i).ok())
            .collect())
    }
}

pub(super) struct Walked {
    pub(super) nodes: Vec<UiNode>,
    /// Walk index of each node's parent (`None` for the window).
    pub(super) parents: Vec<Option<usize>>,
    passwords: Vec<bool>,
    elements: Vec<IUIAutomationElement>,
    pub(super) truncated: bool,
}

impl Walked {
    fn push(&mut self, element: IUIAutomationElement, depth: usize, parent: Option<usize>) {
        let (node, password) = read_node(&element, self.nodes.len(), depth);
        self.nodes.push(node);
        self.parents.push(parent);
        self.passwords.push(password);
        self.elements.push(element);
    }

    pub(super) fn pick(
        &self,
        selector: &UiSelector,
    ) -> Result<(&UiNode, &IUIAutomationElement, bool)> {
        let at = select(&self.nodes, selector)?;
        match (
            self.nodes.get(at),
            self.elements.get(at),
            self.passwords.get(at),
        ) {
            (Some(node), Some(element), Some(password)) => Ok((node, element, *password)),
            _ => Err(Error::ElementNotFound),
        }
    }
}

/// Breadth-first, level by level, over the control view: node indexes are
/// stable whatever the limits. Never uses FindAll(TreeScope_Subtree).
pub(super) fn walk(
    com: &Com,
    hwnd: isize,
    max_nodes: usize,
    max_depth: usize,
    stop: Option<&[i32]>,
    token: &Token,
) -> Result<Walked> {
    let found = |walked: &Walked| {
        stop.is_some_and(|id| walked.nodes.last().is_some_and(|n| n.runtime_id == id))
    };
    let started = Instant::now();
    // SAFETY: `com.automation` is live on the COM-initialised worker thread, and the HWND is only an opaque window handle
    // value; UIA validates it and returns an error for stale handles, mapped to WindowNotFound below.
    let root = unsafe {
        com.automation
            .ElementFromHandleBuildCache(HWND(hwnd as *mut core::ffi::c_void), &com.props)
    }
    .map_err(|e| match com_error("ElementFromHandle", &e) {
        Error::ElementNotFound => Error::WindowNotFound,
        other => other,
    })?;
    let mut walked = Walked {
        nodes: Vec::new(),
        parents: Vec::new(),
        passwords: Vec::new(),
        elements: Vec::new(),
        truncated: false,
    };
    walked.push(root, 0, None);
    if found(&walked) {
        return Ok(walked);
    }
    let mut level_start = 0;
    'walk: for depth in 1..=max_depth.min(HARD_MAX_DEPTH) {
        let level_end = walked.nodes.len();
        if level_start == level_end {
            break;
        }
        for parent in level_start..level_end {
            if token.cancelled() {
                return Err(Error::Uia("request was cancelled".into()));
            }
            if walked.nodes.len() >= max_nodes || started.elapsed() > WALK_BUDGET {
                walked.truncated = true;
                break 'walk;
            }
            let Some(element) = walked.elements.get(parent).cloned() else {
                break 'walk;
            };
            let kids = match children(com, &element) {
                Ok(kids) => kids,
                // The element vanished or refused: skip its subtree.
                Err(Error::ElementNotFound | Error::InvalidArgument(_)) => continue,
                Err(Error::Uia(message)) if !message.contains("did not respond") => continue,
                Err(error) => return Err(error),
            };
            for kid in kids {
                if walked.nodes.len() >= max_nodes {
                    walked.truncated = true;
                    break 'walk;
                }
                walked.push(kid, depth, Some(parent));
                if found(&walked) {
                    break 'walk;
                }
            }
        }
        level_start = level_end;
    }
    Ok(walked)
}

pub(super) fn perform(element: &IUIAutomationElement, action: UiAction) -> Result<()> {
    fn pattern<T: Interface>(
        element: &IUIAutomationElement,
        id: UIA_PATTERN_ID,
        name: &str,
    ) -> Result<T> {
        // SAFETY: `element` is a live IUIAutomationElement used on the COM-initialised worker thread; GetCurrentPatternAs queries
        // an interface by id and returns an owned interface or an error.
        unsafe { element.GetCurrentPatternAs::<T>(id) }.map_err(|e| com_error(name, &e))
    }
    // SAFETY: `element` is a live COM interface on the COM-initialised worker thread, and each pattern interface obtained
    // from it is owned and only used within this block while its call arguments are valid.
    unsafe {
        match action {
            UiAction::Invoke => pattern::<IUIAutomationInvokePattern>(
                element,
                UIA_InvokePatternId,
                "InvokePattern",
            )?
            .Invoke()
            .map_err(|e| action_error("InvokePattern.Invoke", &e)),
            UiAction::Toggle => pattern::<IUIAutomationTogglePattern>(
                element,
                UIA_TogglePatternId,
                "TogglePattern",
            )?
            .Toggle()
            .map_err(|e| action_error("TogglePattern.Toggle", &e)),
            UiAction::Select => pattern::<IUIAutomationSelectionItemPattern>(
                element,
                UIA_SelectionItemPatternId,
                "SelectionItemPattern",
            )?
            .Select()
            .map_err(|e| action_error("SelectionItemPattern.Select", &e)),
            UiAction::Expand => pattern::<IUIAutomationExpandCollapsePattern>(
                element,
                UIA_ExpandCollapsePatternId,
                "ExpandCollapsePattern",
            )?
            .Expand()
            .map_err(|e| action_error("ExpandCollapsePattern.Expand", &e)),
            UiAction::Collapse => pattern::<IUIAutomationExpandCollapsePattern>(
                element,
                UIA_ExpandCollapsePatternId,
                "ExpandCollapsePattern",
            )?
            .Collapse()
            .map_err(|e| action_error("ExpandCollapsePattern.Collapse", &e)),
            UiAction::Focus => element.SetFocus().map_err(|e| action_error("SetFocus", &e)),
        }
    }
}
