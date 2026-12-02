//! The `screensaver` tool: status, resume and stop run the CLI once; pause
//! holds a managed helper process for as long as the session owns it.
use super::session::{Session, decode, text};
use autogui::{Error, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::BufRead;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Saver {
    action: String,
    seconds: Option<u64>,
}

/// Runs the `screensaver` tool.
pub(super) fn call(
    session: &mut Session,
    args: Value,
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    let a: Saver = decode(args)?;
    if a.action == "pause" {
        let seconds = a.seconds.unwrap_or(900);
        if !(1..=86400).contains(&seconds) {
            return Err(Error::InvalidArgument("seconds must be 1..86400"));
        }
        if let Some(pause) = session.pause.as_mut()
            && pause.child.try_wait()?.is_none()
        {
            return Err(Error::InvalidArgument(
                "this session already owns a pause; resume first",
            ));
        }
        session.pause = None;
        check()?;
        let pause = PauseLease::start(seconds)?;
        check()?; // Cancellation during startup drops the lease and restores settings.
        session.pause = Some(pause);
        Ok(text(
            json!({"paused":true,"seconds":seconds,"restore":"timer, resume, or MCP disconnection"}),
        ))
    } else {
        if a.seconds.is_some() || !["status", "resume", "stop"].contains(&a.action.as_str()) {
            return Err(Error::InvalidArgument(
                "screensaver status|pause [seconds]|resume|stop",
            ));
        }
        check()?;
        let output = child_command()?.args(["screensaver", &a.action]).output()?;
        if !output.status.success() {
            return Err(Error::Input(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            ));
        }
        if a.action == "resume" {
            session.pause = None;
        }
        Ok(text(
            json!({"action":a.action,"status_text":String::from_utf8_lossy(&output.stdout).trim()}),
        ))
    }
}

fn child_command() -> Result<Command> {
    let mut command = Command::new(std::env::current_exe()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    Ok(command)
}

/// A running `screensaver pause --managed` helper; dropping it closes the
/// helper's stdin so it restores the user's settings.
pub(super) struct PauseLease {
    child: Child,
    input: Option<ChildStdin>,
}
impl PauseLease {
    fn start(seconds: u64) -> Result<Self> {
        let mut child = child_command()?
            .args(["screensaver", "pause", &seconds.to_string(), "--managed"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let input = child.stdin.take();
        let output = child
            .stdout
            .take()
            .ok_or(Error::Input("pause stdout unavailable".into()))?;
        let mut lease = Self { child, input };
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut lines = std::io::BufReader::new(output).lines();
            let ready = lines
                .next()
                .is_some_and(|line| line.is_ok_and(|s| s == "AUTOGUI_PAUSE_READY"));
            let _ = send.send(ready);
            for line in lines {
                if let Err(e) = line {
                    eprintln!("pause helper output: {e}");
                    break;
                }
            }
        });
        if receive
            .recv_timeout(Duration::from_secs(5))
            .unwrap_or(false)
            && lease.child.try_wait()?.is_none()
        {
            Ok(lease)
        } else {
            Err(Error::Input(
                "pause helper did not start; see stderr and screensaver status".into(),
            ))
        }
    }
}
impl Drop for PauseLease {
    fn drop(&mut self) {
        drop(self.input.take());
        let start = Instant::now();
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        eprintln!(
                            "pause helper failed; run screensaver resume after unlocking Windows"
                        );
                    }
                    break;
                }
                Ok(None) if start.elapsed() < Duration::from_secs(5) => {
                    std::thread::sleep(Duration::from_millis(25))
                }
                _ => {
                    eprintln!("pause helper is still restoring; recovery journal is preserved");
                    break;
                }
            }
        }
    }
}
