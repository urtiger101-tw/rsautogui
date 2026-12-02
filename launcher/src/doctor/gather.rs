//! Orchestration: runs every check against the real environment.
use super::checks::*;
use super::handshake::mcp_handshake;
use super::hosts::{HostEnv, host_checks};
use super::{Check, Status, tr};
use crate::help::Lang;
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

#[cfg(windows)]
fn probe_abi() -> Result<u32, String> {
    crate::windows::abi_version().map_err(|e| e.to_string())
}
#[cfg(not(windows))]
fn probe_abi() -> Result<u32, String> {
    Err("Windows runtime required".into())
}
#[cfg(windows)]
fn probe_session() -> Result<Value, String> {
    crate::windows::session_status().map_err(|e| e.to_string())
}
#[cfg(not(windows))]
fn probe_session() -> Result<Value, String> {
    Err("Windows runtime required".into())
}

/// Asks the adjacent DLL (through a child launcher process) for its version.
fn runtime_version(exe: &Path) -> Result<String, String> {
    let out = Command::new(exe)
        .arg("__runtime-version")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot start {}: {e}", exe.display()))?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        return Err(text
            .lines()
            .next()
            .unwrap_or("runtime version query failed")
            .to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub(super) fn gather(lang: Lang) -> Vec<Check> {
    let exe = std::env::current_exe().unwrap_or_else(|_| "autogui-control.exe".into());
    let dll = crate::runtime_path();
    let dll_check = check_dll(&dll, lang);
    let dll_ok = dll_check.status == Status::Ok;
    let msg = tr(
        lang,
        "runtime DLL not available",
        "找不到可用的執行階段 DLL",
    );
    let missing = || msg.clone();
    let mut checks = vec![dll_check];
    checks.push(check_abi(
        if dll_ok { probe_abi() } else { Err(missing()) },
        crate::EXPECTED_ABI,
        lang,
    ));
    checks.push(check_versions(
        crate::VERSION,
        if dll_ok {
            runtime_version(&exe)
        } else {
            Err(missing())
        },
        lang,
    ));
    checks.push(check_session(
        if dll_ok {
            probe_session()
        } else {
            Err(missing())
        },
        lang,
    ));
    checks.push(check_failsafe(lang));
    checks.push(check_launch_env(
        std::env::var("AUTOGUI_ALLOW_LAUNCH").ok().as_deref(),
        lang,
    ));
    checks.extend(host_checks(&HostEnv::from_process(), &exe, lang));
    checks.push(check_handshake(
        mcp_handshake(&exe, Duration::from_secs(10)),
        autogui_protocol::NAMES.len(),
        lang,
    ));
    checks
}
