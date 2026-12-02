//! MCP self-handshake: spawn the launcher with "mcp" and list its tools.
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Spawns exe with "mcp", performs initialize + tools/list, returns (tool count, ms).
pub(super) fn mcp_handshake(exe: &Path, timeout: Duration) -> Result<(usize, u128), String> {
    let start = Instant::now();
    let mut child = Command::new(exe)
        .arg("mcp")
        .env_remove("AUTOGUI_ALLOW_LAUNCH")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", exe.display()))?;
    let result = handshake_io(&mut child, timeout);
    drop(child.stdin.take());
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && matches!(child.try_wait(), Ok(None)) {
        std::thread::sleep(Duration::from_millis(20));
    }
    if matches!(child.try_wait(), Ok(None)) {
        let _ = child.kill();
        let _ = child.wait();
    }
    result.map(|n| (n, start.elapsed().as_millis()))
}

fn handshake_io(child: &mut std::process::Child, timeout: Duration) -> Result<usize, String> {
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if tx.send(line.unwrap_or_default()).is_err() {
                break;
            }
        }
    });
    let send = |stdin: &mut std::process::ChildStdin, v: Value| {
        writeln!(stdin, "{v}")
            .and_then(|_| stdin.flush())
            .map_err(|e| format!("write failed: {e}"))
    };
    send(
        &mut stdin,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":crate::PROTOCOL,"capabilities":{},"clientInfo":{"name":"autogui-doctor","version":"1"}}}),
    )?;
    let reply = |id: u64| -> Result<Value, String> {
        let line = rx
            .recv_timeout(timeout)
            .map_err(|_| "no reply within timeout".to_string())?;
        let value: Value =
            serde_json::from_str(&line).map_err(|e| format!("bad JSON-RPC reply: {e}"))?;
        if value["id"] != id || !value["error"].is_null() {
            return Err(format!("unexpected reply: {value}"));
        }
        Ok(value)
    };
    reply(1)?;
    send(
        &mut stdin,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )?;
    send(
        &mut stdin,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
    )?;
    let list = reply(2)?;
    let tools = list["result"]["tools"]
        .as_array()
        .ok_or("tools/list has no tools array")?;
    Ok(tools.len())
}
