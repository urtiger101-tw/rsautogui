//! Agent-facing errors: library errors mapped onto the shared MCP tool-error
//! shape (`autogui_protocol::ToolError`), used by the runtime DLL and the
//! in-process `app_control mcp` server alike.
use autogui::Error;
use autogui_protocol::{ErrorCode, ToolError, is_cancellation};
use serde_json::Value;

/// Typed marker for tool arguments that failed to decode (unknown field,
/// wrong type). Carried as an `io::ErrorKind::InvalidInput` so the public
/// `autogui::Error` enum stays unchanged while the message stays dynamic.
#[derive(Debug)]
struct InvalidToolArguments(String);

impl std::fmt::Display for InvalidToolArguments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid tool arguments: {}", self.0)
    }
}

impl std::error::Error for InvalidToolArguments {}

/// The error for arguments that do not match a tool's `inputSchema`.
pub(crate) fn invalid_arguments(detail: impl std::fmt::Display) -> Error {
    Error::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        InvalidToolArguments(detail.to_string()),
    ))
}

/// Typed marker for input that failed after part of it was already sent.
#[derive(Debug)]
struct PartialInput {
    source: Error,
    progress: Progress,
}

#[derive(Debug)]
enum Progress {
    Text(usize, usize),
    Clicks(u32, u32),
}

impl std::fmt::Display for PartialInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.source)
    }
}

impl std::error::Error for PartialInput {}

/// Wraps `source` after `sent` of `total` characters were already typed, so
/// the report states how much arrived and forbids a blind retry.
/// [`Error::Stopped`] is returned unchanged: the stop latch keys on it.
pub(crate) fn partial_input(source: Error, sent: usize, total: usize) -> Error {
    if sent == 0 || matches!(source, Error::Stopped) {
        return source;
    }
    Error::Io(std::io::Error::other(PartialInput {
        source,
        progress: Progress::Text(sent, total),
    }))
}

pub(super) fn partial_click(source: Error, completed: u32, total: u32) -> Error {
    if completed == 0 || matches!(source, Error::Stopped) {
        return source;
    }
    Error::Io(std::io::Error::other(PartialInput {
        source,
        progress: Progress::Clicks(completed, total),
    }))
}

const PARTIAL_HINT: &str = "part of the text is already in the app: do not retry blindly; capture or ui_snapshot the target to see what arrived, then type only the missing part";

fn partial_of(error: &std::io::Error) -> Option<&PartialInput> {
    error.get_ref().and_then(|inner| inner.downcast_ref())
}

/// The error a cancellation check returns once the client cancelled the
/// request or disconnected. Recognised by type, never by its wording.
pub fn cancelled() -> Error {
    Error::Io(autogui_protocol::cancellation(
        "request cancelled or client disconnected",
    ))
}

fn is_invalid_arguments(error: &std::io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|inner| inner.is::<InvalidToolArguments>())
}

/// Stable code, human message, recovery hint and retryability for `error`.
pub fn report(error: &Error) -> ToolError {
    let message = error.to_string();
    let (code, hint) = match error {
        // The inner text: "io: " would only obscure these messages.
        Error::Io(e) if is_cancellation(e) => return ToolError::cancelled(e.to_string()),
        Error::Io(e) if is_invalid_arguments(e) => {
            return ToolError::new(ErrorCode::InvalidArgument, e.to_string()).with_hint(
                "check the tool's inputSchema in tools/list; unknown fields are rejected",
            );
        }
        // not_found messages are written for the agent (window_find, vision
        // programs, templates): "io: " only obscures them.
        Error::Io(e) if e.kind() == std::io::ErrorKind::NotFound && partial_of(e).is_none() => {
            return ToolError::from_io(e);
        }
        Error::Io(e) if let Some(p) = partial_of(e) => {
            let inner = report(&p.source);
            let (sent, total) = match p.progress {
                Progress::Text(sent, total) => (sent, total),
                Progress::Clicks(done, total) => {
                    return ToolError::new(
                        inner.code,
                        format!("{} (at least {done} of {total} clicks sent)", inner.message),
                    )
                    .with_hint("do not repeat the sequence; capture again and inspect the result")
                    .with_retryable(false);
                }
            };
            return ToolError::new(inner.code, format!(
                "{} (after {sent} of {total} characters were already sent; the failing chunk may be partly typed)",
                inner.message
            ))
            .with_hint(if inner.hint.is_empty() {
                PARTIAL_HINT.to_string()
            } else {
                format!("{}. {PARTIAL_HINT}", inner.hint)
            })
            .with_retryable(false);
        }
        Error::WindowNotFound => (
            ErrorCode::WindowNotFound,
            "the window closed or changed identity; re-run windows_list (or window_wait) for fresh targets",
        ),
        Error::PermissionDenied(m) if m.contains("vision delegate") => {
            return ToolError::new(ErrorCode::PermissionDenied, message)
                .with_hint("this server was started by a vision delegate: answer from the screenshot you were given and do not try to act")
                .with_retryable(false);
        }
        Error::PermissionDenied(m) if m.contains("another window covers") => {
            return ToolError::new(ErrorCode::PermissionDenied, message)
                .with_hint("a window in front of the target would be captured or clicked instead; ask the user to move or minimize it, or use display_capture only if a whole-screen capture is intended")
                .with_retryable(false);
        }
        Error::PermissionDenied(m) if m.contains("SetForegroundWindow") => {
            return ToolError::new(ErrorCode::PermissionDenied, message)
                .with_hint("Windows foreground lock or an elevated (administrator) window refused focus; retry window_control activate, or use display_capture then click_at with display to click the window directly")
                .with_retryable(true);
        }
        Error::PermissionDenied(m) if m.contains("foreground") => {
            return ToolError::new(ErrorCode::PermissionDenied, message)
                .with_hint("another window took focus; re-run capture (which activates the target) before sending input")
                .with_retryable(true);
        }
        Error::PermissionDenied(m) if m.contains("AUTOGUI_ALLOW_LAUNCH") => (
            ErrorCode::PermissionDenied,
            "the user must start the MCP server with AUTOGUI_ALLOW_LAUNCH=1 to allow app_launch",
        ),
        Error::PermissionDenied(_) => (
            ErrorCode::PermissionDenied,
            "the target may be elevated or on a secure desktop; run the agent at the same integrity level",
        ),
        Error::FailSafe(_) => (
            ErrorCode::FailSafe,
            "the cursor is on a primary-monitor corner (fail-safe); move it off the corner, then retry",
        ),
        Error::ImageNotFound => (
            ErrorCode::ImageNotFound,
            "call capture to confirm the template is visible; check scale (DPI/zoom) and confidence, or use a more distinctive template",
        ),
        Error::UnsupportedPlatform => (ErrorCode::Unsupported, "this tool works only on Windows"),
        Error::FeatureDisabled(_) => (
            ErrorCode::Unsupported,
            "install an autogui-control build with this feature enabled",
        ),
        Error::Input(_) => (
            ErrorCode::InputFailed,
            "the input backend failed; run session_status to check for a locked, disconnected or secure desktop",
        ),
        Error::Screenshot(_) => (
            ErrorCode::CaptureFailed,
            "screen capture failed; run session_status to check for a locked, disconnected or display-less session",
        ),
        Error::Io(e) if e.kind() == std::io::ErrorKind::TimedOut => (
            ErrorCode::Timeout,
            "the wait did not reach its state in time; raise timeout, or re-observe (windows_list, capture, ui_snapshot) to check the current state",
        ),
        Error::ElementNotFound => (
            ErrorCode::ElementNotFound,
            "no UI element matched; run ui_snapshot again for fresh element refs, or use name_match contains, a role or automation_id",
        ),
        Error::AmbiguousElement(_) => (
            ErrorCode::AmbiguousElement,
            "several UI elements matched; add role or automation_id, or pass an element ref from ui_snapshot",
        ),
        Error::Stopped => (
            ErrorCode::Stopped,
            "the user pressed Ctrl+Alt+F12 to stop; tell the user, and do not resume input until they restart the MCP server",
        ),
        Error::Clipboard(_) => (
            ErrorCode::InputFailed,
            "another program holds the clipboard; retry, or use type_text",
        ),
        Error::Uia(m) if m.starts_with("unconfirmed:") => {
            return ToolError::new(ErrorCode::Internal, message)
                .with_hint("the action may already have taken effect; re-observe with ui_snapshot (or capture) before retrying")
                .with_retryable(false);
        }
        // The hint says "retry once", so the flag must agree.
        Error::Uia(_) => {
            return ToolError::new(ErrorCode::Internal, message)
                .with_hint("UI Automation failed or the app is not responding; retry once, then fall back to capture and pixel tools")
                .with_retryable(true);
        }
        Error::InvalidArgument(m) => {
            // "...; retry" marks a transient race (window moved, focus changed).
            return ToolError::new(ErrorCode::InvalidArgument, message)
                .with_retryable(m.ends_with("retry") || m.contains("; retry "));
        }
        Error::Io(e) => return ToolError::from_io(e).with_message(message),
        // `Error` is non_exhaustive: a variant added later is an internal failure
        // until it gets its own mapping.
        _ => (
            ErrorCode::Internal,
            "unexpected failure; re-observe before retrying",
        ),
    };
    ToolError::new(code, message).with_hint(hint)
}

/// Error text for people and older agents: the message plus a recovery hint.
pub fn describe(error: &Error) -> String {
    report(error).text()
}

/// The complete `isError` tool result for `error`.
pub fn result(error: &Error) -> Value {
    report(error).to_result()
}

#[cfg(test)]
mod tests {
    use super::*;
    use autogui::Point;

    #[test]
    fn describe_adds_recovery_hints_per_variant() {
        let cases: Vec<(Error, &str)> = vec![
            (Error::WindowNotFound, "windows_list"),
            (
                Error::PermissionDenied("SetForegroundWindow"),
                "display_capture",
            ),
            (
                Error::PermissionDenied("target window lost foreground focus"),
                "capture",
            ),
            (
                Error::PermissionDenied("app_launch disabled; set AUTOGUI_ALLOW_LAUNCH=1"),
                "AUTOGUI_ALLOW_LAUNCH=1 to allow",
            ),
            (Error::PermissionDenied("other"), "integrity"),
            (Error::FailSafe(Point::new(0, 0)), "corner"),
            (Error::ImageNotFound, "scale"),
            (Error::UnsupportedPlatform, "Windows"),
            (Error::FeatureDisabled("opencv"), "feature"),
            (Error::Input("enigo".into()), "session_status"),
            (Error::Screenshot("dxgi".into()), "session_status"),
            (
                Error::Io(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "timed out waiting for window state",
                )),
                "raise timeout",
            ),
        ];
        for (error, hint) in cases {
            let text = describe(&error);
            assert!(text.starts_with(&error.to_string()), "{text}");
            assert!(text.contains("Hint: "), "{text}");
            assert!(text.contains(hint), "{text}");
        }
        // Typed cancellation: the clean inner message, then the hint.
        assert_eq!(
            describe(&crate::mcp::errors::cancelled()),
            "request cancelled or client disconnected. Hint: request was cancelled or the client disconnected; no further input was sent"
        );
        for error in [
            Error::InvalidArgument("capture expired; capture again"),
            Error::Io(std::io::Error::other("disk")),
        ] {
            assert_eq!(describe(&error), error.to_string());
        }
    }

    #[test]
    fn errors_carry_stable_codes_and_retryability() {
        let cases: Vec<(Error, &str, bool)> = vec![
            (Error::WindowNotFound, "window_not_found", false),
            (Error::ImageNotFound, "image_not_found", true),
            (Error::FailSafe(Point::new(0, 0)), "fail_safe", true),
            (
                Error::PermissionDenied("SetForegroundWindow"),
                "permission_denied",
                true,
            ),
            (
                Error::PermissionDenied("app_launch disabled; set AUTOGUI_ALLOW_LAUNCH=1"),
                "permission_denied",
                false,
            ),
            (
                Error::InvalidArgument("x required"),
                "invalid_argument",
                false,
            ),
            (
                Error::InvalidArgument("window moved during capture; retry"),
                "invalid_argument",
                true,
            ),
            (
                crate::mcp::errors::invalid_arguments("unknown field"),
                "invalid_argument",
                false,
            ),
            (Error::Input("enigo".into()), "input_failed", true),
            (Error::Screenshot("dxgi".into()), "capture_failed", true),
            (Error::UnsupportedPlatform, "unsupported", false),
            (Error::FeatureDisabled("opencv"), "unsupported", false),
            (
                Error::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, "late")),
                "timeout",
                true,
            ),
            (crate::mcp::errors::cancelled(), "cancelled", true),
            // Wording alone never means cancellation.
            (
                Error::Input("request cancelled or client disconnected".into()),
                "input_failed",
                true,
            ),
            (
                Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, "gone")),
                "not_found",
                false,
            ),
            (Error::Io(std::io::Error::other("disk")), "internal", false),
            (Error::Uia("pattern failed".into()), "internal", true),
            (
                Error::Uia("unconfirmed: the action may have run".into()),
                "internal",
                false,
            ),
        ];
        for (error, code, retryable) in cases {
            let r = crate::mcp::errors::result(&error);
            assert_eq!(r["isError"], true);
            let s = &r["structuredContent"];
            assert_eq!(s["code"], code, "{error}");
            assert_eq!(s["retryable"], retryable, "{error}");
            // Typed I/O markers report their inner text without "io: ".
            let message = error.to_string();
            let expected = match &error {
                Error::Io(e)
                    if autogui_protocol::is_cancellation(e)
                        || e.kind() == std::io::ErrorKind::InvalidInput
                        || e.kind() == std::io::ErrorKind::NotFound =>
                {
                    e.to_string()
                }
                _ => message,
            };
            assert_eq!(s["message"], expected);
            assert_eq!(r["content"][0]["text"], describe(&error));
            assert_eq!(s["hint"].is_string(), !report(&error).hint.is_empty());
        }
    }

    #[test]
    fn interrupted_clicks_preserve_the_code_and_prevent_blind_replay() {
        let error = report(&partial_click(
            Error::PermissionDenied("lost foreground"),
            1,
            2,
        ));
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        assert!(error.message.contains("1 of 2 clicks"));
        assert!(!error.retryable);
        assert!(matches!(
            partial_click(Error::Stopped, 1, 3),
            Error::Stopped
        ));
        assert_eq!(
            report(&partial_click(cancelled(), 1, 2)).code,
            ErrorCode::Cancelled
        );
    }

    #[test]
    fn partial_type_text_failure_reports_progress_and_forbids_blind_retry() {
        let failed = partial_input(Error::Input("enigo".into()), 32, 100);
        let r = report(&failed);
        assert!(r.message.contains("32 of 100 characters"), "{}", r.message);
        assert!(r.hint.contains("do not retry blindly"), "{}", r.hint);
        assert!(!r.retryable);
        // The inner hint survives, with the partial-input note appended.
        let corner = report(&partial_input(Error::FailSafe(Point::new(0, 0)), 3, 9));
        assert!(
            corner
                .hint
                .starts_with("the cursor is on a primary-monitor corner")
        );
        assert!(corner.hint.contains("do not retry blindly"));
        // Nothing sent yet: the original error (and its retryability) stays.
        assert!(report(&partial_input(Error::Input("enigo".into()), 0, 100)).retryable);
        // The stop latch keys on the plain variant.
        assert!(matches!(
            partial_input(Error::Stopped, 5, 10),
            Error::Stopped
        ));
        // A cancelled run keeps its code but is no longer blindly retryable.
        let cancelled = report(&partial_input(cancelled(), 5, 10));
        assert_eq!(cancelled.code, ErrorCode::Cancelled);
        assert!(!cancelled.retryable);
    }
}
