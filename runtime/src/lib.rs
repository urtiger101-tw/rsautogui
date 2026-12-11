//! Versioned C boundary: no Rust allocator or unwinding crosses the DLL boundary.
#![warn(clippy::unwrap_used, clippy::expect_used)]
use autogui_control_core as app;
#[cfg(feature = "agent")]
use serde_json::Value;
#[cfg(feature = "agent")]
use std::cell::RefCell;
use std::ffi::c_void;

#[cfg(feature = "agent")]
thread_local! { static SESSION: RefCell<app::mcp::session::Session> = RefCell::new(Default::default()); }
type Check = unsafe extern "C" fn(*mut c_void) -> bool;
type Reply = unsafe extern "C" fn(*mut c_void, *const u8, usize);

#[unsafe(no_mangle)]
pub extern "C" fn autogui_abi_version() -> u32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn autogui_cli_main() -> i32 {
    // Exit codes are documented in autogui-control --help; 70 = internal error.
    std::panic::catch_unwind(app::cli::run_cli).unwrap_or(app::cli::EXIT_INTERNAL)
}

/// # Safety
/// Input must reference len readable bytes. Callback/context must remain valid
/// during the synchronous call. Reply bytes are borrowed only inside callback.
#[cfg(feature = "agent")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn autogui_call_json(
    input: *const u8,
    len: usize,
    check: Check,
    reply: Reply,
    context: *mut c_void,
) -> i32 {
    if input.is_null() || len > 1_048_576 {
        return 1;
    }
    let result = std::panic::catch_unwind(|| {
        // SAFETY: `input` is non-null (checked above) and the caller guarantees `len`
        // readable bytes for this call.
        let bytes = unsafe { std::slice::from_raw_parts(input, len) };
        let request: Value = serde_json::from_slice(bytes).map_err(std::io::Error::other)?;
        let name = request["name"]
            .as_str()
            .ok_or_else(|| std::io::Error::other("missing name"))?;
        let check = || {
            // SAFETY: the caller guarantees `check`/`context` stay valid for this call.
            if unsafe { check(context) } {
                Ok(())
            } else {
                Err(app::mcp::errors::cancelled())
            }
        };
        let value = SESSION.with(|s| {
            s.borrow_mut()
                .call(name, request["arguments"].clone(), &check)
        });
        let value = match value {
            Ok(v) => v,
            Err(e) => app::mcp::errors::result(&e),
        };
        let bytes = serde_json::to_vec(&value).map_err(std::io::Error::other)?;
        // SAFETY: `bytes` is live for the call; the caller guarantees `reply`/`context`.
        unsafe { reply(context, bytes.as_ptr(), bytes.len()) };
        Ok::<(), std::io::Error>(())
    });
    if matches!(result, Ok(Ok(()))) { 0 } else { 1 }
}

/// Without the `agent` feature there is no MCP session: the export stays so the
/// launcher can load the DLL, and every call reports failure (1).
///
/// # Safety
/// Same contract as the `agent` build; no argument is read.
#[cfg(not(feature = "agent"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn autogui_call_json(
    _input: *const u8,
    _len: usize,
    _check: Check,
    _reply: Reply,
    _context: *mut c_void,
) -> i32 {
    1
}

#[cfg(feature = "agent")]
#[unsafe(no_mangle)]
pub extern "C" fn autogui_session_close() {
    let _ = std::panic::catch_unwind(|| SESSION.with(|s| *s.borrow_mut() = Default::default()));
}

#[cfg(not(feature = "agent"))]
#[unsafe(no_mangle)]
pub extern "C" fn autogui_session_close() {}
