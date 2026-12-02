use serde_json::{Value, json};
use std::cell::Cell;
use std::ffi::c_void;
use std::io::{Error, Result};
use std::panic::{AssertUnwindSafe, catch_unwind};
use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::*;

type Check = unsafe extern "C" fn(*mut c_void) -> bool;
type Reply = unsafe extern "C" fn(*mut c_void, *const u8, usize);
type Call = unsafe extern "C" fn(*const u8, usize, Check, Reply, *mut c_void) -> i32;
type Close = unsafe extern "C" fn();
struct Engine {
    _handle: HMODULE,
    call: Call,
    close: Close,
}

/// Owns one `LoadLibraryExW` reference and releases it with `FreeLibrary` on drop.
struct Library(HMODULE);

impl Library {
    /// Gives up ownership and keeps the module mapped for the process lifetime.
    fn into_raw(self) -> HMODULE {
        let handle = self.0;
        std::mem::forget(self);
        handle
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a non-null module handle obtained from a successful
        // LoadLibraryExW call that this guard owns exactly once.
        unsafe { FreeLibrary(self.0) };
    }
}

fn open_library() -> Result<Library> {
    let path = crate::runtime_path();
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `path` is a NUL-terminated UTF-16 buffer that outlives the call; the
    // file handle argument must be null and the flags are a valid combination.
    let handle = unsafe {
        LoadLibraryExW(
            path.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if handle.is_null() {
        return Err(Error::other(format!(
            "Cannot load adjacent autogui_runtime.dll: {}. Keep EXE and DLL together.",
            Error::last_os_error()
        )));
    }
    Ok(Library(handle))
}

/// Reads the exported ABI version from a loaded module.
///
/// # Safety
/// `handle` must be a live module handle. If it exports `autogui_abi_version`, that
/// export must have the signature `extern "C" fn() -> u32`.
unsafe fn read_abi(handle: HMODULE) -> Result<u32> {
    // SAFETY: `handle` is live per this function's contract; the name is NUL-terminated.
    let abi = unsafe { GetProcAddress(handle, c"autogui_abi_version".as_ptr().cast()) }
        .ok_or_else(|| Error::other("Runtime ABI export missing"))?;
    // SAFETY: the export has the documented signature (see function contract); both
    // sides are plain function pointers.
    let abi: unsafe extern "C" fn() -> u32 = unsafe { std::mem::transmute(abi) };
    // SAFETY: the module stays loaded for the duration of this call (caller's handle).
    Ok(unsafe { abi() })
}

/// ABI version reported by the adjacent DLL (no compatibility check).
pub(super) fn abi_version() -> Result<u32> {
    let library = open_library()?;
    // SAFETY: `library` keeps the module loaded until after the call returns; the
    // returned `u32` is a plain value that does not reference the module.
    let version = unsafe { read_abi(library.0) };
    drop(library);
    version
}

/// Read-only session_status tool result (parsed JSON payload).
pub(super) fn session_status() -> Result<Value> {
    use super::mcp::Handler;
    let reply = LazyEngine::default().call("session_status", json!({}), &|| Ok(()))?;
    if reply["isError"] == true {
        return Err(Error::other(
            reply["content"][0]["text"]
                .as_str()
                .unwrap_or("session_status failed")
                .to_string(),
        ));
    }
    let text = reply["content"][0]["text"]
        .as_str()
        .ok_or_else(|| Error::other("session_status returned no text"))?;
    serde_json::from_str(text).map_err(Error::other)
}

impl Engine {
    fn load() -> Result<Self> {
        let library = open_library()?;
        let handle = library.0;
        // SAFETY: `library` is alive; the runtime exports `autogui_abi_version` as
        // `extern "C" fn() -> u32`.
        if unsafe { read_abi(handle) }? != crate::EXPECTED_ABI {
            return Err(Error::other("Runtime ABI version mismatch"));
        }
        // SAFETY: `handle` is live (guarded by `library`); the name is NUL-terminated.
        let call = unsafe { GetProcAddress(handle, c"autogui_call_json".as_ptr().cast()) }
            .ok_or_else(|| Error::other("Runtime call export missing"))?;
        // SAFETY: as above.
        let close = unsafe { GetProcAddress(handle, c"autogui_session_close".as_ptr().cast()) }
            .ok_or_else(|| Error::other("Runtime close export missing"))?;
        // SAFETY: the ABI version matched, so these exports have the `Call` / `Close`
        // signatures declared above. The module is then kept loaded for the whole
        // process (`into_raw`), so the function pointers never dangle.
        let (call, close) = unsafe {
            (
                std::mem::transmute::<unsafe extern "system" fn() -> isize, Call>(call),
                std::mem::transmute::<unsafe extern "system" fn() -> isize, Close>(close),
            )
        };
        Ok(Self {
            _handle: library.into_raw(),
            call,
            close,
        })
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: `close` points into the module this Engine keeps loaded.
        unsafe { (self.close)() };
        // Intentionally no FreeLibrary: keep the module mapped until process exit
        // because Rust TLS destructors and any completing pause-output thread still
        // reference runtime code.
    }
}
#[derive(Default)]
pub(super) struct LazyEngine {
    engine: Option<Engine>,
}

/// Largest reply payload accepted from the runtime (20 MiB).
const MAX_REPLY_BYTES: usize = 20 * 1024 * 1024;

struct Context<'a> {
    check: &'a dyn Fn() -> Result<()>,
    output: Option<Vec<u8>>,
    /// The runtime offered a reply larger than `MAX_REPLY_BYTES`.
    truncated: bool,
    /// A callback panicked (caught here so it never unwinds into the DLL).
    callback_panicked: Cell<bool>,
}

/// Cancellation callback. If the closure panics we return `false`, which the runtime
/// treats as "cancelled" (it maps it to a cancelled error and stops the tool call).
/// Cancelling is the conservative choice: a broken check must never let input
/// automation keep running.
unsafe extern "C" fn check(context: *mut c_void) -> bool {
    // SAFETY: the launcher passes a pointer to a live `Context` for the duration of
    // the synchronous `autogui_call_json` call; only a shared reference is created.
    let context = unsafe { &*(context as *const Context<'_>) };
    match catch_unwind(AssertUnwindSafe(|| (context.check)().is_ok())) {
        Ok(ok) => ok,
        Err(_) => {
            context.callback_panicked.set(true);
            false
        }
    }
}

/// Stores a runtime reply. Null pointers and payloads over `MAX_REPLY_BYTES` are
/// rejected (the latter is recorded in `truncated`).
fn store_reply(context: &mut Context<'_>, bytes: *const u8, len: usize) {
    if bytes.is_null() {
        return;
    }
    if len > MAX_REPLY_BYTES {
        context.truncated = true;
        return;
    }
    // SAFETY: the runtime guarantees `bytes` points to `len` readable bytes for the
    // duration of the callback; it is non-null and bounded above, and copied here.
    context.output = Some(unsafe { std::slice::from_raw_parts(bytes, len) }.to_vec());
}

unsafe extern "C" fn reply(context: *mut c_void, bytes: *const u8, len: usize) {
    // SAFETY: the launcher passes a pointer to a live `Context` that only this
    // synchronous call touches; the runtime does not call `check` re-entrantly
    // while `reply` runs.
    let context = unsafe { &mut *(context as *mut Context<'_>) };
    if catch_unwind(AssertUnwindSafe(|| store_reply(context, bytes, len))).is_err() {
        // Drop the payload (e.g. allocation failure) and record the failure.
        context.output = None;
        context.callback_panicked.set(true);
    }
}
impl super::mcp::Handler for LazyEngine {
    fn call(
        &mut self,
        name: &str,
        args: Value,
        check_cancelled: &dyn Fn() -> Result<()>,
    ) -> Result<Value> {
        if self.engine.is_none() {
            self.engine = Some(Engine::load()?);
        }
        let engine = self
            .engine
            .as_ref()
            .ok_or_else(|| Error::other("runtime unavailable"))?;
        let input = serde_json::to_vec(&json!({"name":name,"arguments":args}))?;
        let mut context = Context {
            check: check_cancelled,
            output: None,
            truncated: false,
            callback_panicked: Cell::new(false),
        };
        // SAFETY: `input` and `context` outlive this synchronous call; `check` and
        // `reply` match the `Check` / `Reply` ABI and only touch `context`.
        let status = unsafe {
            (engine.call)(
                input.as_ptr(),
                input.len(),
                check,
                reply,
                (&mut context as *mut Context<'_>).cast(),
            )
        };
        if context.callback_panicked.get() {
            return Err(Error::other(
                "Launcher callback panicked during runtime call",
            ));
        }
        if status != 0 {
            return Err(Error::other("Runtime call failed at ABI boundary"));
        }
        if context.truncated {
            return Err(Error::other(format!(
                "Runtime reply exceeded the {MAX_REPLY_BYTES}-byte (20 MiB) limit and was discarded"
            )));
        }
        serde_json::from_slice(
            &context
                .output
                .ok_or_else(|| Error::other("Runtime returned no response"))?,
        )
        .map_err(Error::other)
    }
}
/// Runs the runtime CLI; returns its exit code.
pub(super) fn run_cli() -> Result<i32> {
    let engine = Engine::load()?;
    // SAFETY: `engine._handle` is a live module handle; the name is NUL-terminated.
    let entry = unsafe { GetProcAddress(engine._handle, c"autogui_cli_main".as_ptr().cast()) }
        .ok_or_else(|| Error::other("Runtime CLI export missing"))?;
    // SAFETY: ABI version was verified by `Engine::load`, so `autogui_cli_main` has
    // the signature `extern "C" fn() -> i32`.
    let entry: unsafe extern "C" fn() -> i32 = unsafe { std::mem::transmute(entry) };
    // SAFETY: the module stays loaded for the process lifetime (see `Engine::drop`).
    Ok(unsafe { entry() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(check: &dyn Fn() -> Result<()>) -> Context<'_> {
        Context {
            check,
            output: None,
            truncated: false,
            callback_panicked: Cell::new(false),
        }
    }
    fn raw(c: &mut Context<'_>) -> *mut c_void {
        (c as *mut Context<'_>).cast()
    }

    #[test]
    fn reply_stores_normal_payload() {
        let ok = || Ok(());
        let mut c = ctx(&ok);
        let data = b"{\"a\":1}";
        // SAFETY: `c` and `data` are live; pointer/length describe `data`.
        unsafe { reply(raw(&mut c), data.as_ptr(), data.len()) };
        assert_eq!(c.output.as_deref(), Some(&data[..]));
        assert!(!c.truncated && !c.callback_panicked.get());
    }

    #[test]
    fn reply_flags_over_limit_without_reading() {
        let ok = || Ok(());
        let mut c = ctx(&ok);
        let byte = 0u8;
        // SAFETY: the over-limit branch never dereferences the pointer.
        unsafe { reply(raw(&mut c), &byte, MAX_REPLY_BYTES + 1) };
        assert!(c.truncated);
        assert!(c.output.is_none());
    }

    #[test]
    fn reply_ignores_null_and_accepts_empty() {
        let ok = || Ok(());
        let mut c = ctx(&ok);
        // SAFETY: null is rejected before any read.
        unsafe { reply(raw(&mut c), std::ptr::null(), 0) };
        assert!(c.output.is_none() && !c.truncated);
        let byte = 0u8;
        // SAFETY: zero-length slice from a valid pointer.
        unsafe { reply(raw(&mut c), &byte, 0) };
        assert_eq!(c.output.as_deref(), Some(&[][..]));
    }

    #[test]
    fn check_maps_result_and_cancels_on_panic() {
        let ok = || Ok(());
        let mut c = ctx(&ok);
        // SAFETY: `c` is live.
        assert!(unsafe { check(raw(&mut c)) });
        let cancel = || Err(Error::other("cancelled"));
        let mut c = ctx(&cancel);
        // SAFETY: `c` is live.
        assert!(!unsafe { check(raw(&mut c)) });
        let boom = || -> Result<()> { panic!("boom") };
        let mut c = ctx(&boom);
        // SAFETY: `c` is live.
        assert!(!unsafe { check(raw(&mut c)) });
        assert!(c.callback_panicked.get());
    }
}
