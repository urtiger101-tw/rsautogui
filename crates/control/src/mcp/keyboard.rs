//! Keyboard tools: `type_text` and `hotkey`.
use super::errors::partial_input;
use super::input::type_chunks;
use super::session::{Session, decode, text};
use crate::cli::active;
use autogui::{AutoGui, Error, FakeBackend, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TypeText {
    target: String,
    text: String,
    chunk_pause_ms: Option<u64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hotkey {
    target: String,
    keys: Vec<String>,
    presses: Option<u32>,
}

/// The emergency stop chord is never injected: `GetAsyncKeyState`
/// also sees synthetic keys, so sending it would stop the session itself.
fn is_stop_chord(keys: &[&str]) -> bool {
    let has = |names: &[&str]| {
        keys.iter()
            .any(|k| names.contains(&k.trim().to_ascii_lowercase().as_str()))
    };
    has(&["ctrl", "ctrlleft", "ctrlright", "control"])
        && has(&["alt", "altleft", "altright", "option"])
        && has(&["f12"])
}

/// Rejects unknown key names using a throwaway fake backend, so validation
/// never activates a window or sends input.
pub(super) fn validate_keys(keys: &[&str]) -> Result<()> {
    if is_stop_chord(keys) {
        return Err(Error::InvalidArgument(
            "ctrl+alt+f12 is reserved for the emergency stop and is never sent",
        ));
    }
    let mut fake = AutoGui::with_fake(FakeBackend::new(1, 1));
    fake.settings_mut().failsafe = false;
    fake.settings_mut().pause = Duration::ZERO;
    fake.hotkey(keys)
}

/// Runs `type_text` or `hotkey`.
pub(super) fn call(
    session: &mut Session,
    name: &str,
    args: Value,
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    match name {
        "type_text" => type_text(session, args, check),
        "hotkey" => hotkey(session, args, check),
        _ => Err(Error::InvalidArgument("unknown tool")),
    }
}

fn type_text(session: &mut Session, args: Value, check: &dyn Fn() -> Result<()>) -> Result<Value> {
    let a: TypeText = decode(args)?;
    if a.chunk_pause_ms
        .is_some_and(|pause| !(5..=25).contains(&pause))
    {
        return Err(Error::InvalidArgument("chunk_pause_ms must be 5..25"));
    }
    let count = a.text.chars().count();
    if count > 4096 {
        return Err(Error::InvalidArgument(
            "text exceeds 4096 characters; send smaller chunks",
        ));
    }
    let window = session.target(&a.target)?;
    check()?;
    window.activate()?;
    type_counted(&a.text, count, |chunk| {
        check()?;
        active(&window)?;
        let gui = session.gui()?;
        let Some(pause) = a.chunk_pause_ms else {
            return gui.write(chunk, Duration::ZERO);
        };
        crate::cli::with_pause(gui, Duration::from_millis(pause), |gui| {
            gui.write(chunk, Duration::ZERO)
        })
    })?;
    Ok(text(
        json!({"characters_sent":count,"note":"input sent; capture/inspect the app to confirm its result"}),
    ))
}

/// Sends `text` in chunks; a failure after some chunks went out is wrapped
/// with the number of characters (Unicode scalar values) already sent.
fn type_counted(text: &str, total: usize, mut send: impl FnMut(&str) -> Result<()>) -> Result<()> {
    let mut sent = 0;
    type_chunks(text, |chunk| {
        send(chunk)?;
        sent += chunk.chars().count();
        Ok(())
    })
    .map_err(|e| partial_input(e, sent, total))
}

fn hotkey(session: &mut Session, args: Value, check: &dyn Fn() -> Result<()>) -> Result<Value> {
    let a: Hotkey = decode(args)?;
    if a.keys.is_empty() || a.keys.len() > 8 || a.keys.iter().any(|k| k.is_empty() || k.len() > 32)
    {
        return Err(Error::InvalidArgument(
            "use 1..8 canonical keys, e.g. ctrl,a or enter",
        ));
    }
    let presses = a.presses.unwrap_or(1);
    if !(1..=50).contains(&presses) {
        return Err(Error::InvalidArgument("presses must be 1..50"));
    }
    let keys: Vec<&str> = a.keys.iter().map(String::as_str).collect();
    // Unknown key names fail here, before focus changes.
    validate_keys(&keys)?;
    let window = session.target(&a.target)?;
    check()?;
    window.activate()?;
    for _ in 0..presses {
        active(&window)?;
        check()?;
        session.gui()?.hotkey(&keys)?;
    }
    Ok(text(json!({"keys_sent":a.keys,"presses":presses})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::errors::report;

    #[test]
    fn rejects_unsafe_pacing_before_activation() {
        for pause in [0, 4, 26] {
            let args = json!({"target":"missing","text":"hi","chunk_pause_ms":pause});
            assert!(
                matches!(type_text(&mut Session::default(),args,&||Ok(())),Err(Error::InvalidArgument(m)) if m.contains("chunk_pause_ms"))
            );
        }
    }

    #[test]
    fn full_length_input_preserves_unicode_and_chunk_checks() {
        let text = "中🙂a".chars().cycle().take(4096).collect::<String>();
        let mut received = String::new();
        let mut calls = 0;
        type_counted(&text, 4096, |chunk| {
            assert_eq!(chunk.chars().count(), 32);
            received.push_str(chunk);
            calls += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, 128);
        assert_eq!(received, text);
    }

    #[test]
    fn scoped_pause_restores_on_failure() {
        let mut gui = AutoGui::with_fake(FakeBackend::new(1, 1));
        let original = gui.settings_mut().pause;
        let err = crate::cli::with_pause(&mut gui, Duration::from_millis(5), |gui| {
            assert_eq!(gui.settings_mut().pause, Duration::from_millis(5));
            Err::<(), _>(Error::Stopped)
        });
        assert!(matches!(err, Err(Error::Stopped)));
        assert_eq!(gui.settings_mut().pause, original);
    }

    #[test]
    fn failure_after_chunks_reports_the_characters_already_sent() {
        // 70 characters: chunks of 32, 32 and 6; CJK and astral (surrogate
        // pair in UTF-16) characters each count once.
        let text: String = "漢😀a".chars().cycle().take(70).collect();
        let total = text.chars().count();
        assert_eq!(total, 70);
        let mut calls = 0;
        let error = type_counted(&text, total, |_| {
            calls += 1;
            if calls == 3 {
                Err(Error::Input("enigo".into()))
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        let r = report(&error);
        assert!(r.message.contains("64 of 70 characters"), "{}", r.message);
        assert!(!r.retryable);
        // Failing on the first chunk keeps the plain, retryable error.
        let error = type_counted(&text, total, |_| Err(Error::Input("enigo".into()))).unwrap_err();
        assert!(report(&error).retryable);
        // Success sends everything.
        assert!(type_counted(&text, total, |_| Ok(())).is_ok());
    }
}
