//! JSON-RPC wire helpers: bounded line reads, replies and per-request cancellation state.
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::io::{Error, Result};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

const MAX_MESSAGE: usize = 1_048_576;

#[derive(Default)]
pub(super) struct Interrupts {
    pub(super) closed: AtomicBool,
    /// Per-request cancellation flags. `handle` clones one `Arc` out under the
    /// lock, so cancellation polls afterwards never touch the map.
    pub(super) pending: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

impl Interrupts {
    pub(super) fn cancel(&self, id: &Value) {
        if let Ok(pending) = self.pending.lock()
            && let Some(cancelled) = pending.get(&id.to_string())
        {
            cancelled.store(true, Ordering::Relaxed);
        }
    }
    /// The flag of a registered request (`None` for unknown ids), or an error
    /// when the state is unavailable.
    pub(super) fn flag(&self, key: &str) -> Result<Option<Arc<AtomicBool>>> {
        let pending = self
            .pending
            .lock()
            .map_err(|_| Error::other("cancellation state unavailable"))?;
        Ok(pending.get(key).cloned())
    }
    pub(super) fn finish(&self, key: &str) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(key);
        }
    }
}

/// One outgoing JSON-RPC message.
pub(super) enum Reply {
    Value(Value),
    /// Already serialized (the cached `tools/list` response).
    Raw(String),
}

impl Reply {
    pub(super) fn into_line(self) -> Result<String> {
        match self {
            Self::Value(value) => serde_json::to_string(&value).map_err(Error::other),
            Self::Raw(text) => Ok(text),
        }
    }
}

pub(super) fn write_response(output: &Mutex<std::io::Stdout>, response: Reply) -> Result<()> {
    let line = response.into_line()?;
    let mut output = output
        .lock()
        .map_err(|_| Error::other("MCP output lock poisoned"))?;
    output.write_all(line.as_bytes())?;
    writeln!(output)?;
    output.flush()
}

/// A JSON-RPC id: string or integer.
pub(super) fn valid_id(id: &Value) -> bool {
    id.is_string() || id.is_i64() || id.is_u64()
}

/// The id to echo in an error: the request's own when valid, else null.
pub(super) fn reply_id(id: Option<&Value>) -> Value {
    id.filter(|v| valid_id(v)).cloned().unwrap_or(Value::Null)
}

pub(super) fn error(id: Value, code: i32, message: &str) -> Reply {
    Reply::Value(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
}
pub(super) fn error_data(id: Value, code: i32, message: &str, data: Value) -> Reply {
    Reply::Value(
        json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message,"data":data}}),
    )
}
pub(super) fn result(id: Value, value: Value) -> Reply {
    Reply::Value(json!({"jsonrpc":"2.0","id":id,"result":value}))
}

/// Some Windows hosts (e.g. Windows PowerShell 5.1 redirecting stdin) prefix the
/// stream with a UTF-8 byte-order mark; JSON-RPC itself never contains one.
pub(super) fn strip_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)
}

/// One line from stdin.
#[derive(Debug, PartialEq)]
pub(super) enum Line {
    Message(Vec<u8>),
    /// The line exceeded [`MAX_MESSAGE`]; it was discarded up to its newline.
    Oversize,
}

/// Reads one line. A line over [`MAX_MESSAGE`] is consumed without being kept
/// (memory stays bounded) and reported as [`Line::Oversize`], so the next call
/// continues with the following line.
pub(super) fn read_message(reader: &mut impl BufRead) -> std::io::Result<Option<Line>> {
    let mut bytes = Vec::new();
    let mut oversize = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(if oversize {
                Some(Line::Oversize)
            } else if bytes.is_empty() {
                None
            } else {
                Some(Line::Message(bytes))
            });
        }
        let newline = available.iter().position(|b| *b == b'\n');
        let count = newline.map_or(available.len(), |n| n + 1);
        if !oversize && bytes.len() + count > MAX_MESSAGE {
            oversize = true;
            bytes = Vec::new();
        }
        if !oversize {
            bytes.extend_from_slice(&available[..count]);
        }
        reader.consume(count);
        if newline.is_some() {
            return Ok(Some(if oversize {
                Line::Oversize
            } else {
                Line::Message(bytes)
            }));
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::server::request_check;

    #[test]
    fn cancellation_ignores_completed_ids_and_does_not_poison_reuse() {
        let state = Interrupts::default();
        for id in 0..100 {
            state.cancel(&json!(id));
        }
        assert!(state.pending.lock().unwrap().is_empty());
        register(&state, "1");
        state.cancel(&json!(1));
        assert!(flag_of(&state, "1").load(Ordering::Relaxed));
        state.finish("1");
        state.cancel(&json!(1));
        assert!(state.pending.lock().unwrap().is_empty());
        register(&state, "1");
        assert!(!flag_of(&state, "1").load(Ordering::Relaxed));
    }
    pub(in crate::server) fn register(state: &Interrupts, key: &str) {
        state
            .pending
            .lock()
            .unwrap()
            .insert(key.into(), Arc::new(AtomicBool::new(false)));
    }
    fn flag_of(state: &Interrupts, key: &str) -> Arc<AtomicBool> {
        state.flag(key).unwrap().unwrap()
    }
    #[test]
    fn cancel_from_another_thread_is_seen_without_the_map_lock() {
        let state = Arc::new(Interrupts::default());
        register(&state, "7");
        let flag = flag_of(&state, "7");
        assert!(request_check(&state, &Ok(Some(flag.clone())), true).is_ok());
        let other = state.clone();
        std::thread::spawn(move || other.cancel(&json!(7)))
            .join()
            .unwrap();
        // Hold the map lock: the poll must not need it.
        let _held = state.pending.lock().unwrap();
        assert!(request_check(&state, &Ok(Some(flag)), true).is_err());
        // Unknown ids are never cancelled.
        assert!(request_check(&state, &Ok(None), false).is_ok());
    }
    #[test]
    fn utf8_bom_is_ignored() {
        let message = b"\xEF\xBB\xBF{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n";
        let value: Value = serde_json::from_slice(strip_bom(message)).unwrap();
        assert_eq!(value["method"], "ping");
        assert_eq!(strip_bom(b"{}"), b"{}");
    }
    #[test]
    fn bounded_lines() {
        let mut reader = std::io::Cursor::new(b"{}\n{}\n");
        assert_eq!(
            read_message(&mut reader).unwrap(),
            Some(Line::Message(b"{}\n".to_vec()))
        );
        assert_eq!(
            read_message(&mut reader).unwrap(),
            Some(Line::Message(b"{}\n".to_vec()))
        );
        assert_eq!(read_message(&mut reader).unwrap(), None);
    }
    #[test]
    fn oversize_line_is_discarded_and_the_next_line_is_read() {
        let mut data = vec![b'x'; MAX_MESSAGE + 10];
        data.extend_from_slice(b"\n{\"ok\":1}\n");
        let mut reader = std::io::BufReader::with_capacity(4096, std::io::Cursor::new(data));
        assert_eq!(read_message(&mut reader).unwrap(), Some(Line::Oversize));
        assert_eq!(
            read_message(&mut reader).unwrap(),
            Some(Line::Message(b"{\"ok\":1}\n".to_vec()))
        );
        assert_eq!(read_message(&mut reader).unwrap(), None);
        // An oversize last line without a newline is still reported once.
        let mut reader = std::io::Cursor::new(vec![b'x'; MAX_MESSAGE + 1]);
        assert_eq!(read_message(&mut reader).unwrap(), Some(Line::Oversize));
        assert_eq!(read_message(&mut reader).unwrap(), None);
    }
}
