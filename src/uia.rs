//! Windows UI Automation: accessibility-tree snapshots, element
//! selectors and pattern actions.
//!
//! The COM work lives in `uia_win.rs`, on one dedicated MTA worker thread
//! owned by [`UiAutomation`]; only plain data crosses threads. This file holds
//! the public types, the pure selector/rendering logic and the stub used off
//! Windows (`UnsupportedPlatform`) or without the `uia` feature
//! (`FeatureDisabled("uia")`).
//!
//! Element text (names, values) comes from other applications: treat it as
//! untrusted data. Values of password fields are never returned.
// Helpers used only by the COM backend are dead in stub builds.
#![cfg_attr(not(all(windows, feature = "uia")), allow(dead_code))]

use std::time::Duration;

use crate::error::{Error, Result};
use crate::types::{Point, Rect};
use crate::window::Window;

pub(crate) mod selector;
#[cfg(test)]
mod testing;
pub(crate) mod text;
pub(crate) mod tree;

use selector::{resolve_limit, validate_selector};
use tree::{finish, tree_order, validate_options, walk_limit};

/// Longest wait for one request by the plain (non-`_within`) methods.
pub(crate) const UI_CALL_TIMEOUT: Duration = Duration::from_secs(15);
/// Message prefix of errors after an action was sent but not confirmed.
pub(crate) const UNCONFIRMED: &str =
    "unconfirmed: action sent but unconfirmed; re-observe with ui_snapshot before retrying";

/// Hard cap on nodes visited by one walk, whatever the caller asks for.
pub(crate) const HARD_MAX_NODES: usize = 5000;
/// Hard cap on walk depth.
pub(crate) const HARD_MAX_DEPTH: usize = 64;
/// Nodes visited when a snapshot filters by `query`/`role`, so matches deeper
/// than `max_nodes` unfiltered nodes can still be found.
pub(crate) const FILTERED_WALK_NODES: usize = 1000;
/// Nodes visited to resolve a name/role/automation_id selector. The node
/// cap bounds the cost, so resolution walks to [`HARD_MAX_DEPTH`].
pub(crate) const RESOLVE_WALK_NODES: usize = 1000;
/// Characters kept from an element name or value.
pub(crate) const MAX_NAME_CHARS: usize = 512;
pub(crate) const MAX_VALUE_CHARS: usize = 4096;

/// Pattern names reported in [`UiNode::patterns`].
pub(crate) const PATTERN_INVOKE: &str = "invoke";
pub(crate) const PATTERN_TOGGLE: &str = "toggle";
pub(crate) const PATTERN_SELECT: &str = "select";
pub(crate) const PATTERN_EXPAND: &str = "expand_collapse";
pub(crate) const PATTERN_VALUE: &str = "value";
pub(crate) const PATTERN_FOCUS: &str = "focus";

/// What [`UiAutomation::snapshot`] walks and returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiSnapshotOptions {
    /// Case-insensitive substring of the name or automation id.
    pub query: Option<String>,
    /// Control type name such as `Button` (case-insensitive).
    pub role: Option<String>,
    /// Most nodes returned (default 150).
    pub max_nodes: usize,
    /// Deepest level walked; the window itself is depth 0 (default 12).
    pub max_depth: usize,
}

impl Default for UiSnapshotOptions {
    fn default() -> Self {
        Self {
            query: None,
            role: None,
            max_nodes: 150,
            max_depth: 12,
        }
    }
}

/// One element of the control view. `index` is its breadth-first position in
/// the window's tree, stable while the tree does not change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiNode {
    pub index: usize,
    pub depth: usize,
    /// Control type name: `Button`, `Edit`, `MenuItem`, ...
    pub role: String,
    pub name: String,
    pub automation_id: String,
    /// Bounding rectangle in Windows desktop physical pixels (like window rects).
    pub rect: Rect,
    pub enabled: bool,
    pub focused: bool,
    pub offscreen: bool,
    /// Available actions: `invoke`, `toggle`, `select`, `expand_collapse`,
    /// `value`, `focus`.
    pub patterns: Vec<String>,
    /// ValuePattern value; `None` without a ValuePattern and for passwords.
    pub value: Option<String>,
    /// UIA RuntimeId: identifies the element while it exists; empty when
    /// the provider does not report one.
    pub runtime_id: Vec<i32>,
}

/// A bounded view of a window's UI Automation tree. The walk is
/// breadth-first (that is what `index` numbers); `nodes` are listed in tree
/// (depth-first) order so indentation by `depth` reads as a tree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UiSnapshot {
    pub nodes: Vec<UiNode>,
    /// True when the node limit cut the walk or the result short.
    pub truncated: bool,
}

/// How [`UiSelector::name`] is compared; both are case-insensitive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NameMatch {
    Exact,
    #[default]
    Contains,
}

/// Picks exactly one element. All given fields must match. With
/// `NameMatch::Contains`, several matches of which exactly one has the exact
/// name resolve to that one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UiSelector {
    pub index: Option<usize>,
    pub name: Option<String>,
    pub name_match: NameMatch,
    pub role: Option<String>,
    pub automation_id: Option<String>,
    /// Exact UIA RuntimeId (from [`UiNode::runtime_id`]); pins the selector
    /// to that element even when look-alike siblings exist.
    pub runtime_id: Option<Vec<i32>>,
}

/// Pattern-based element actions; none of them moves the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiAction {
    /// InvokePattern.
    Invoke,
    /// TogglePattern.
    Toggle,
    /// SelectionItemPattern.
    Select,
    /// ExpandCollapsePattern.
    Expand,
    /// ExpandCollapsePattern.
    Collapse,
    /// SetFocus.
    Focus,
}

/// UI Automation client. All COM objects live on one worker thread; a call
/// that does not finish in time abandons that worker and the next call starts
/// a fresh one.
pub struct UiAutomation {
    engine: platform::Engine,
}

impl std::fmt::Debug for UiAutomation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UiAutomation")
    }
}

impl UiAutomation {
    /// Starts the worker thread and connects to UI Automation.
    pub fn new() -> Result<Self> {
        Ok(Self {
            engine: platform::Engine::new()?,
        })
    }

    /// Walks `window` breadth-first within the option limits.
    pub fn snapshot(&mut self, window: &Window, options: &UiSnapshotOptions) -> Result<UiSnapshot> {
        self.snapshot_within(window, options, UI_CALL_TIMEOUT, &|| Ok(()))
    }

    /// Re-walks `window` and returns the single element matching `selector`.
    pub fn resolve(&mut self, window: &Window, selector: &UiSelector) -> Result<UiNode> {
        self.resolve_within(window, selector, UI_CALL_TIMEOUT, &|| Ok(()))
    }

    /// Resolves `selector` and performs `action` through its UIA pattern.
    /// Unsupported patterns and disabled elements are `InvalidArgument`.
    pub fn act(
        &mut self,
        window: &Window,
        selector: &UiSelector,
        action: UiAction,
    ) -> Result<UiNode> {
        self.act_within(window, selector, action, UI_CALL_TIMEOUT, &|| Ok(()))
    }

    /// Sets the element's ValuePattern value and returns the value read back
    /// (empty for password fields, whose value is never read).
    pub fn set_value(
        &mut self,
        window: &Window,
        selector: &UiSelector,
        text: &str,
    ) -> Result<String> {
        self.set_value_within(window, selector, text, UI_CALL_TIMEOUT, &|| Ok(()))
    }

    /// [`snapshot`](Self::snapshot) that waits at most `timeout` and calls
    /// `check` (cancellation, emergency stop) every few milliseconds while
    /// the worker runs; the first `check` error is returned at once.
    pub fn snapshot_within(
        &mut self,
        window: &Window,
        options: &UiSnapshotOptions,
        timeout: Duration,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<UiSnapshot> {
        validate_options(options)?;
        window.title()?; // validates the HWND and its original process/thread
        let (nodes, parents, truncated) = self.engine.walk(
            window.hwnd(),
            walk_limit(options),
            options.max_depth,
            timeout,
            check,
        )?;
        Ok(finish(tree_order(nodes, &parents), truncated, options))
    }

    /// [`resolve`](Self::resolve) with a `timeout` and a `check` callback.
    pub fn resolve_within(
        &mut self,
        window: &Window,
        selector: &UiSelector,
        timeout: Duration,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<UiNode> {
        self.resolve_at_point_within(window, selector, None, timeout, check)
    }

    /// Resolve a selector and optionally require a physical desktop point
    /// to hit that control or its text/image decoration. The hit test runs
    /// on the UIA worker under the same deadline as the lookup.
    pub fn resolve_at_point_within(
        &mut self,
        window: &Window,
        selector: &UiSelector,
        point: Option<Point>,
        timeout: Duration,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<UiNode> {
        validate_selector(selector)?;
        window.title()?;
        self.engine.resolve(
            window.hwnd(),
            selector.clone(),
            resolve_limit(selector),
            point,
            timeout,
            check,
        )
    }

    /// [`act`](Self::act) with a `timeout` and a `check` callback. When
    /// `check` fails or the timeout passes before the action starts, the
    /// action is never performed; once it has started, a timeout is an
    /// "unconfirmed" [`Error::Uia`].
    pub fn act_within(
        &mut self,
        window: &Window,
        selector: &UiSelector,
        action: UiAction,
        timeout: Duration,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<UiNode> {
        validate_selector(selector)?;
        window.title()?;
        before_mutation(window)?;
        let node = self.engine.act(
            window.hwnd(),
            selector.clone(),
            resolve_limit(selector),
            action,
            timeout,
            check,
        )?;
        after_mutation(window)?;
        Ok(node)
    }

    /// [`set_value`](Self::set_value) with a `timeout` and a `check`
    /// callback, with the same guarantees as [`act_within`](Self::act_within).
    pub fn set_value_within(
        &mut self,
        window: &Window,
        selector: &UiSelector,
        text: &str,
        timeout: Duration,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<String> {
        validate_selector(selector)?;
        window.title()?;
        before_mutation(window)?;
        let value = self.engine.set_value(
            window.hwnd(),
            selector.clone(),
            resolve_limit(selector),
            text.to_owned(),
            timeout,
            check,
        )?;
        after_mutation(window)?;
        Ok(value)
    }
}

fn before_mutation(window: &Window) -> Result<()> {
    #[cfg(windows)]
    {
        crate::window_win::check_failsafe(&window.settings)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        Ok(())
    }
}

fn after_mutation(window: &Window) -> Result<()> {
    before_mutation(window)?;
    if !window.settings.pause.is_zero() {
        std::thread::sleep(window.settings.pause);
    }
    Ok(())
}

/// The error for platforms or builds without UI Automation.
#[cfg_attr(all(windows, feature = "uia"), allow(dead_code))]
pub(crate) fn unavailable(windows: bool) -> Error {
    if windows {
        Error::FeatureDisabled("uia")
    } else {
        Error::UnsupportedPlatform
    }
}

#[cfg(all(windows, feature = "uia"))]
use crate::uia_win as platform;

#[cfg(not(all(windows, feature = "uia")))]
mod stub;
#[cfg(not(all(windows, feature = "uia")))]
use stub as platform;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn unavailable_error_types() {
        assert!(matches!(unavailable(true), Error::FeatureDisabled("uia")));
        assert!(matches!(unavailable(false), Error::UnsupportedPlatform));
    }

    #[cfg(not(all(windows, feature = "uia")))]
    #[test]
    fn new_fails_without_windows_uia() {
        let error = UiAutomation::new().unwrap_err();
        if cfg!(windows) {
            assert!(matches!(error, Error::FeatureDisabled("uia")));
        } else {
            assert!(matches!(error, Error::UnsupportedPlatform));
        }
    }
}
