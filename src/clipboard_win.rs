//! Windows clipboard access through `user32` / `kernel32` (SPEC §20).

use std::ffi::c_void;
use std::ptr;
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{GetLastError, GlobalFree};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};

use crate::clipboard::{decode_utf16_until_nul, encode_utf16_nul};
use crate::error::{Error, Result};

const CF_UNICODETEXT: u32 = 13;
const OPEN_ATTEMPTS: u32 = 5;
const OPEN_RETRY_DELAY: Duration = Duration::from_millis(20);

fn step_error(step: &str) -> Error {
    // SAFETY: GetLastError has no preconditions.
    let code = unsafe { GetLastError() };
    Error::Clipboard(format!("{step} failed (Win32 error {code})"))
}

/// Holds the clipboard open; closes it on every path when dropped.
struct ClipboardGuard;

impl ClipboardGuard {
    fn open() -> Result<Self> {
        for attempt in 0..OPEN_ATTEMPTS {
            // SAFETY: a null owner window is allowed; the guard closes the clipboard.
            if unsafe { OpenClipboard(ptr::null_mut()) } != 0 {
                return Ok(Self);
            }
            if attempt + 1 < OPEN_ATTEMPTS {
                thread::sleep(OPEN_RETRY_DELAY);
            }
        }
        Err(step_error("OpenClipboard"))
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: this guard opened the clipboard on this thread.
        unsafe {
            CloseClipboard();
        }
    }
}

/// Holds a global memory block locked; unlocks it when dropped, on every path.
struct GlobalLockGuard {
    handle: *mut c_void,
}

impl GlobalLockGuard {
    /// Locks `handle` and returns its base address together with the guard.
    fn lock(handle: *mut c_void) -> Result<(Self, *const u16)> {
        // SAFETY: handle is a global memory handle owned by the open clipboard;
        // a null return is checked below and no pointer is used before that.
        let locked = unsafe { GlobalLock(handle) };
        if locked.is_null() {
            return Err(step_error("GlobalLock"));
        }
        Ok((Self { handle }, locked.cast::<u16>()))
    }
}

impl Drop for GlobalLockGuard {
    fn drop(&mut self) {
        // SAFETY: this guard locked `handle` in `lock`; the return value is not
        // an error signal (zero also means the lock count reached zero).
        unsafe {
            GlobalUnlock(self.handle);
        }
    }
}

pub(crate) fn get_text() -> Result<Option<String>> {
    // Hold the clipboard before probing the format so another program cannot
    // change it between the availability check and GetClipboardData.
    let _guard = ClipboardGuard::open()?;
    // SAFETY: the format id is a documented constant and the clipboard is open
    // on this thread.
    if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) } == 0 {
        return Ok(None);
    }
    // SAFETY: the clipboard is open on this thread.
    let handle = unsafe { GetClipboardData(CF_UNICODETEXT) };
    if handle.is_null() {
        return Err(step_error("GetClipboardData"));
    }
    let (_lock, locked) = GlobalLockGuard::lock(handle)?;
    // SAFETY: the block is locked (guarded by `_lock`) and holds GlobalSize
    // bytes; the slice is bounded by that size and decoding stops at the
    // first NUL.
    let text = unsafe {
        let capacity = GlobalSize(handle) / std::mem::size_of::<u16>();
        let slice = std::slice::from_raw_parts(locked, capacity);
        decode_utf16_until_nul(slice)
    };
    Ok(Some(text))
}

/// Registered formats that keep a write out of Windows clipboard history,
/// cloud clipboard sync and clipboard monitors, with the DWORD stored for
/// each (the first accepts any data). Text pasted by automation may be a
/// secret, so it must not outlive the paste.
pub(crate) const PRIVATE_FORMATS: [(&str, u32); 3] = [
    ("ExcludeClipboardContentFromMonitorProcessing", 0),
    ("CanIncludeInClipboardHistory", 0),
    ("CanUploadToCloudClipboard", 0),
];

/// Copies `data` into a new movable global block and hands it to the open
/// clipboard as `format`. The caller must hold the clipboard open.
fn put(format: u32, data: &[u8], step: &str) -> Result<()> {
    // SAFETY: allocates a movable global block; freed below on failure.
    let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, data.len()) };
    if handle.is_null() {
        return Err(step_error("GlobalAlloc"));
    }
    // SAFETY: handle is a fresh block of `data.len()` bytes.
    let dest = unsafe { GlobalLock(handle) }.cast::<u8>();
    if dest.is_null() {
        // SAFETY: the block was allocated above and has not been shared.
        unsafe {
            GlobalFree(handle);
        }
        return Err(step_error("GlobalLock"));
    }
    // SAFETY: dest has room for `data.len()` bytes in the locked block, and
    // the source is a separate Rust slice, so the ranges do not overlap.
    unsafe {
        ptr::copy_nonoverlapping(data.as_ptr(), dest, data.len());
        GlobalUnlock(handle);
    }
    // SAFETY: the clipboard is open on this thread (caller contract); on
    // success the system owns the block, on failure it is still ours.
    let stored = unsafe { SetClipboardData(format, handle) };
    if stored.is_null() {
        let error = step_error(step);
        // SAFETY: the clipboard refused the block, so this code still owns it.
        unsafe {
            GlobalFree(handle);
        }
        return Err(error);
    }
    Ok(())
}

/// Replaces the clipboard with `text`, marked so that Windows keeps it out
/// of clipboard history and cloud clipboard (SPEC §20). Fails closed: if a
/// marker cannot be set, the text is not placed either.
pub(crate) fn set_text(text: &str) -> Result<()> {
    let units = encode_utf16_nul(text);
    let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_ne_bytes()).collect();
    let _guard = ClipboardGuard::open()?;
    // SAFETY: the clipboard is open on this thread.
    if unsafe { EmptyClipboard() } == 0 {
        return Err(step_error("EmptyClipboard"));
    }
    for (name, value) in PRIVATE_FORMATS {
        let wide = encode_utf16_nul(name);
        // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call.
        let format = unsafe { RegisterClipboardFormatW(wide.as_ptr()) };
        if format == 0 {
            return Err(step_error("RegisterClipboardFormatW"));
        }
        put(format, &value.to_ne_bytes(), "SetClipboardData")?;
    }
    put(CF_UNICODETEXT, &bytes, "SetClipboardData")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_formats_keep_text_out_of_history_and_cloud() {
        let names: Vec<&str> = PRIVATE_FORMATS.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            names,
            [
                "ExcludeClipboardContentFromMonitorProcessing",
                "CanIncludeInClipboardHistory",
                "CanUploadToCloudClipboard"
            ]
        );
        // Both opt-outs are documented as a DWORD 0.
        assert!(PRIVATE_FORMATS[1..].iter().all(|(_, v)| *v == 0));
    }

    /// Writes the real clipboard (replacing the user's clipboard text).
    #[test]
    #[ignore = "writes the real clipboard; set AUTOGUI_LIVE=1"]
    fn live_set_text_adds_the_private_formats() {
        if std::env::var("AUTOGUI_LIVE").as_deref() != Ok("1") {
            return;
        }
        set_text("autogui private clipboard test").unwrap();
        let _guard = ClipboardGuard::open().unwrap();
        for (name, _) in PRIVATE_FORMATS {
            let wide = encode_utf16_nul(name);
            // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call.
            let format = unsafe { RegisterClipboardFormatW(wide.as_ptr()) };
            assert_ne!(format, 0, "{name}");
            // SAFETY: the clipboard is open on this thread.
            assert_ne!(unsafe { IsClipboardFormatAvailable(format) }, 0, "{name}");
        }
        // SAFETY: the clipboard is open on this thread.
        assert_ne!(unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) }, 0);
    }
}
