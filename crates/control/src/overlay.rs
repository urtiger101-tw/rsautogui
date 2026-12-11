//! On-screen notice while an agent works (SPEC §22): a small,
//! semi-transparent, click-through window at the top centre of the primary
//! monitor that reads "Computer use! Don't move!" and names the emergency
//! stop chord.
//!
//! - It never takes focus or mouse input (`WS_EX_NOACTIVATE`,
//!   `WS_EX_TRANSPARENT`, `HTTRANSPARENT`), so foreground checks, clicks and
//!   `WindowFromPoint` hit-tests see the windows underneath.
//! - It is excluded from screen capture (`WDA_EXCLUDEFROMCAPTURE`), so
//!   screenshots, template matching and `wait_change` never see it.
//! - `windows_list` skips it ([`is_overlay`]).
//! - [`touch`] shows it for [`IDLE`] after the latest tool call; [`hide`]
//!   removes it at once (emergency stop, session end).
//! - [`mark`] shows the action marker (`crate::marker`) on a second
//!   window with the same click-through, no-focus and capture-excluded
//!   styles: a red ring at the input point, a short label, a drag polyline
//!   or an element frame. It lingers for the given time, then hides itself;
//!   [`hide`] and Ctrl+Alt+F12 remove it at once.
//!
//! One UI thread per process owns both windows; callers only update atomics
//! and post messages. Off Windows every function is a no-op.
#[cfg(not(windows))]
use crate::marker::Marker;
use std::time::Duration;

/// How long the notice stays after the latest tool call.
pub(crate) const IDLE: Duration = Duration::from_secs(15);

/// First line of the notice.
pub(crate) const HEADLINE: &str = "Computer use! Don't move!";

/// Second line of the notice: `AUTOGUI_LANG` when set (the CLI path),
/// otherwise the Windows display language (MCP servers have no flag).
pub(crate) fn subline() -> &'static str {
    let zh = if std::env::var_os("AUTOGUI_LANG").is_some() {
        crate::cli::lang::zh()
    } else {
        windows_ui_is_chinese()
    };
    if zh {
        "按 Ctrl+Alt+F12 緊急停止"
    } else {
        "Ctrl+Alt+F12 = emergency stop"
    }
}

#[cfg(windows)]
fn windows_ui_is_chinese() -> bool {
    // SAFETY: no arguments; returns the user's UI language id.
    let lang = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
    lang & 0x3ff == 0x04 // LANG_CHINESE
}

#[cfg(not(windows))]
fn windows_ui_is_chinese() -> bool {
    false
}

#[cfg(windows)]
pub(crate) use imp::{hide, is_overlay, mark, touch};

#[cfg(not(windows))]
pub(crate) fn touch() {}
#[cfg(not(windows))]
pub(crate) fn mark(_marker: Marker, _ttl: Duration) {}
#[cfg(not(windows))]
pub(crate) fn hide() {}
#[cfg(not(windows))]
pub(crate) fn is_overlay(_hwnd: isize) -> bool {
    false
}

#[cfg(windows)]
mod imp;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notice_text_and_timing() {
        assert_eq!(HEADLINE, "Computer use! Don't move!");
        assert!(subline().contains("Ctrl+Alt+F12"));
        assert!(IDLE >= Duration::from_secs(5));
    }

    #[test]
    fn unknown_windows_are_not_the_overlay() {
        assert!(!is_overlay(0));
        assert!(!is_overlay(0x1234));
    }

    #[test]
    fn mark_and_hide_are_safe_without_a_window() {
        use crate::marker::{Marker, TTL};
        // Unit tests never touch() (the overlay setting is off), so there is
        // no overlay thread: both calls must be quiet no-ops.
        mark(Marker::at(autogui::Point::new(10, 10), "click"), TTL);
        mark(Marker::at(autogui::Point::new(-10, -10), ""), Duration::MAX);
        hide();
        hide();
        assert!(!is_overlay(0));
    }

    /// The marker never shows up in a capture of the pixels under it.
    #[cfg(all(windows, feature = "os"))]
    #[test]
    #[ignore = "shows the on-screen notice and marker; requires AUTOGUI_LIVE=1"]
    fn marker_is_excluded_from_capture() {
        use crate::marker::{Marker, TTL};
        use autogui::{AutoGui, Point, Rect};
        assert_eq!(std::env::var("AUTOGUI_LIVE").ok().as_deref(), Some("1"));
        let mut gui = AutoGui::new().expect("backend");
        let size = gui.size().expect("screen size");
        let centre = Point::new(size.width / 2, size.height / 2);
        let region = Rect::new(centre.x - 32, centre.y - 32, 64, 64);
        touch();
        // Let the overlay thread create its windows.
        std::thread::sleep(Duration::from_millis(300));
        let before = gui.screenshot_region(region).expect("capture");
        mark(Marker::at(centre, "click").with_rect(region), TTL);
        std::thread::sleep(Duration::from_millis(150));
        let during = gui.screenshot_region(region).expect("capture");
        hide();
        assert_eq!(before, during, "the marker must not appear in captures");
    }
}
