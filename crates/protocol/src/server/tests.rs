use super::wire::tests::register;
use super::*;

fn json(reply: Reply) -> Value {
    serde_json::from_str(&reply.into_line().unwrap()).unwrap()
}
#[derive(Default)]
struct Invalid;
impl Handler for Invalid {
    fn call(&mut self, _: &str, _: Value, _: &dyn Fn() -> Result<()>) -> Result<Value> {
        Err(Error::other("fixture rejects arguments"))
    }
}
/// Succeeds with a structured result, like the runtime.
#[derive(Default)]
struct Echo;
impl Handler for Echo {
    fn call(&mut self, name: &str, _: Value, _: &dyn Fn() -> Result<()>) -> Result<Value> {
        if name == "cursor_position" {
            return Err(Error::other(
                "Cannot load adjacent autogui_runtime.dll: gone. Keep EXE and DLL together.",
            ));
        }
        let value = json!({"x":1,"y":2});
        Ok(json!({"content":[{"type":"text","text":value.to_string()}],
            "structuredContent":value,"isError":false}))
    }
}
fn call<T: Handler>(s: &mut Server<T>, id: i64, method: &str, params: Value) -> Value {
    json(
        s.dispatch(
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
            &|| Ok(()),
        )
        .unwrap(),
    )
}
fn ready<T: Handler>(s: &mut Server<T>, version: &str) -> Value {
    let init = call(
        s,
        100,
        "initialize",
        json!({"protocolVersion":version,"capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}),
    );
    assert!(
        s.dispatch(
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            &|| Ok(())
        )
        .is_none()
    );
    init
}
#[test]
fn lifecycle_and_protocol_errors() {
    let mut s = Server::<Invalid>::default();
    let pre = call(&mut s, 1, "tools/list", json!({}));
    assert_eq!(pre["error"]["code"], -32002);
    assert!(pre["error"]["data"]["hint"].is_string());
    let init = ready(&mut s, "future");
    assert_eq!(init["result"]["protocolVersion"], VERSION);
    let info = &init["result"]["serverInfo"];
    assert_eq!(info["name"], "autogui-control");
    assert_eq!(info["title"], "AutoGui Windows Control");
    assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
    let caps = &init["result"]["capabilities"];
    assert_eq!(caps["tools"]["listChanged"], false);
    assert!(caps["logging"].is_object());
    assert!(caps.get("resources").is_none() && caps.get("prompts").is_none());
    let list = call(&mut s, 3, "tools/list", json!({}));
    assert_eq!(list["id"], 3);
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), NAMES.len());
    assert!(tools.iter().all(|t| t["outputSchema"].is_object()));
    let unknown = call(&mut s, 4, "tools/call", json!({"name":"shell"}));
    assert_eq!(unknown["error"]["code"], -32602);
    assert_eq!(unknown["error"]["data"]["name"], "shell");
    let failed = call(
        &mut s,
        5,
        "tools/call",
        json!({"name":"type_text","arguments":{"target":"bad","text":"x","extra":1}}),
    );
    assert_eq!(failed["result"]["isError"], true);
    assert_eq!(failed["result"]["structuredContent"]["code"], "internal");
    assert_eq!(
        failed["result"]["content"][0]["text"],
        "fixture rejects arguments"
    );
    assert_eq!(
        call(&mut s, 6, "initialize", json!({}))["error"]["code"],
        -32600
    );
    let missing = call(&mut s, 7, "nope/method", json!({}));
    assert_eq!(missing["error"]["code"], -32601);
    assert_eq!(missing["error"]["data"]["method"], "nope/method");
    for (method, key) in [
        ("resources/list", "resources"),
        ("resources/templates/list", "resourceTemplates"),
        ("prompts/list", "prompts"),
    ] {
        assert_eq!(call(&mut s, 8, method, json!({}))["result"][key], json!([]));
    }
    // String ids survive the pre-serialized tools/list path.
    let raw = s
        .dispatch(
            json!({"jsonrpc":"2.0","id":"a\"b","method":"tools/list"}),
            &|| Ok(()),
        )
        .unwrap();
    assert_eq!(json(raw)["id"], "a\"b");
}
#[test]
fn structured_content_follows_negotiated_version() {
    for (version, structured) in [
        ("2025-11-25", true),
        ("2025-06-18", true),
        ("2025-03-26", false),
        ("2024-11-05", false),
    ] {
        let mut s = Server::<Echo>::default();
        assert_eq!(ready(&mut s, version)["result"]["protocolVersion"], version);
        let ok = call(&mut s, 1, "tools/call", json!({"name":"hotkey"}));
        assert_eq!(
            ok["result"].get("structuredContent").is_some(),
            structured,
            "{version}"
        );
        assert_eq!(ok["result"]["content"][0]["text"], r#"{"x":1,"y":2}"#);
        let err = call(&mut s, 2, "tools/call", json!({"name":"cursor_position"}));
        assert_eq!(err["result"]["isError"], true);
        assert!(
            err["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Hint: ")
        );
        if structured {
            let e = &err["result"]["structuredContent"];
            assert_eq!(e["code"], "runtime_unavailable");
            assert_eq!(e["retryable"], false);
            assert!(e["hint"].is_string());
        } else {
            assert!(err["result"].get("structuredContent").is_none());
        }
    }
}
#[test]
fn logging_level_filters_lease_notifications() {
    let mut s = Server::<Echo>::default();
    ready(&mut s, VERSION);
    assert_eq!(
        call(&mut s, 1, "logging/setLevel", json!({"level":"loud"}))["error"]["code"],
        -32602
    );
    call(
        &mut s,
        2,
        "tools/call",
        json!({"name":"screensaver","arguments":{"action":"pause","seconds":30}}),
    );
    let notice = s.outbox.pop().unwrap();
    assert_eq!(notice["method"], "notifications/message");
    assert_eq!(notice["params"]["level"], "notice");
    assert!(notice.get("id").is_none());
    assert!(
        notice["params"]["data"]
            .as_str()
            .unwrap()
            .contains("30 seconds")
    );
    call(
        &mut s,
        3,
        "tools/call",
        json!({"name":"screensaver","arguments":{"action":"status"}}),
    );
    assert!(s.outbox.is_empty());
    assert_eq!(
        call(&mut s, 4, "logging/setLevel", json!({"level":"error"}))["result"],
        json!({})
    );
    call(
        &mut s,
        5,
        "tools/call",
        json!({"name":"screensaver","arguments":{"action":"resume"}}),
    );
    assert!(s.outbox.is_empty());
}
/// Records which tools ran and fails when its check fails, like the
/// runtime does at its first cancellation check.
#[derive(Default)]
struct Recorder {
    ran: Vec<String>,
}
impl Handler for Recorder {
    fn call(&mut self, name: &str, _: Value, check: &dyn Fn() -> Result<()>) -> Result<Value> {
        check()?;
        self.ran.push(name.into());
        Ok(json!({"content":[{"type":"text","text":"{}"}],"structuredContent":{},"isError":false}))
    }
}
fn queued(id: i64, name: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":{}}})
}
fn only(replies: Vec<Reply>) -> Value {
    let mut replies = replies.into_iter();
    let reply = json(replies.next().unwrap());
    assert!(replies.next().is_none());
    reply
}
#[test]
fn queued_requests_after_eof_run_read_only_tools_only() {
    let mut s = Server::<Recorder>::default();
    ready(&mut s, VERSION);
    let interrupts = Interrupts::default();
    interrupts.closed.store(true, Ordering::SeqCst);
    for (id, name) in [(1, "session_status"), (2, "windows_list")] {
        register(&interrupts, &id.to_string());
        let reply = only(handle(&mut s, &interrupts, queued(id, name)));
        assert_eq!(reply["id"], id);
        assert_eq!(reply["result"]["isError"], false, "{name}: {reply}");
    }
    for (id, name) in [(3, "type_text"), (4, "click_at"), (5, "window_control")] {
        register(&interrupts, &id.to_string());
        let reply = only(handle(&mut s, &interrupts, queued(id, name)));
        let error = &reply["result"]["structuredContent"];
        assert_eq!(reply["result"]["isError"], true, "{name}");
        assert_eq!(error["code"], "cancelled", "{name}");
        assert!(
            error["message"].as_str().unwrap().contains("disconnected"),
            "{reply}"
        );
    }
    assert_eq!(s.tools.ran, ["session_status", "windows_list"]);
    assert!(interrupts.pending.lock().unwrap().is_empty());
    // Non-tool requests are still answered after EOF.
    let list = only(handle(
        &mut s,
        &interrupts,
        json!({"jsonrpc":"2.0","id":6,"method":"tools/list"}),
    ));
    assert!(list["result"]["tools"].is_array());
}
#[test]
fn cancelled_request_is_refused_even_when_read_only() {
    let mut s = Server::<Recorder>::default();
    ready(&mut s, VERSION);
    let interrupts = Interrupts::default();
    register(&interrupts, "1");
    interrupts.cancel(&json!(1));
    let reply = only(handle(&mut s, &interrupts, queued(1, "session_status")));
    assert_eq!(reply["result"]["structuredContent"]["code"], "cancelled");
    let reply = only(handle(&mut s, &interrupts, queued(2, "type_text")));
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert_eq!(s.tools.ran, ["type_text"]);
}

fn read_all(input: Vec<u8>, queued_start: usize, requests_start: usize) -> (Vec<Work>, Interrupts) {
    let state = Interrupts::default();
    let (send, receive) = mpsc::channel();
    let queued = AtomicUsize::new(queued_start);
    let requests = AtomicUsize::new(requests_start);
    read_loop(
        std::io::Cursor::new(input),
        &state,
        &send,
        &queued,
        &requests,
    );
    drop(send);
    (receive.into_iter().collect(), state)
}
fn as_reply(work: &Work) -> Value {
    match work {
        Work::Reply(Reply::Value(v)) => v.clone(),
        _ => panic!("expected a reply"),
    }
}
fn as_message(work: &Work) -> &Value {
    match work {
        Work::Message(v) => v,
        _ => panic!("expected a message"),
    }
}

#[test]
fn oversize_line_gets_an_error_and_later_lines_are_served() {
    let mut input = br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#.to_vec();
    input.push(b'\n');
    input.extend(vec![b'x'; 1_100_000]);
    input.push(b'\n');
    input.extend_from_slice(br#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#);
    input.push(b'\n');
    let (work, _) = read_all(input, 0, 0);
    assert_eq!(work.len(), 3);
    assert_eq!(as_message(&work[0])["id"], 1);
    let error = as_reply(&work[1]);
    assert_eq!(error["id"], Value::Null);
    assert_eq!(error["error"]["code"], -32600);
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("1 MiB")
    );
    assert_eq!(as_message(&work[2])["id"], 2);
}

#[test]
fn reader_replies_keep_request_order() {
    let input = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\nnot json\n{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n";
    let (work, _) = read_all(input.to_vec(), 0, 0);
    // request 1, parse error, duplicate id 1, request 2: one queue, one order.
    assert_eq!(work.len(), 4);
    assert_eq!(as_message(&work[0])["id"], 1);
    assert_eq!(as_reply(&work[1])["error"]["code"], -32700);
    let duplicate = as_reply(&work[2]);
    assert_eq!(duplicate["id"], 1);
    assert_eq!(duplicate["error"]["code"], -32600);
    assert_eq!(as_message(&work[3])["id"], 2);
}

#[test]
fn busy_reply_is_queued_behind_earlier_requests() {
    let input = b"{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"ping\"}\n";
    let (work, state) = read_all(input.to_vec(), MAX_QUEUED_REQUESTS, MAX_QUEUED_REQUESTS);
    assert_eq!(work.len(), 1);
    let busy = as_reply(&work[0]);
    assert_eq!(busy["id"], 9);
    assert_eq!(busy["error"]["code"], -32000);
    assert!(state.pending.lock().unwrap().is_empty());
}

#[test]
fn invalid_request_with_a_valid_id_answers_with_that_id() {
    let mut s = Server::<Invalid>::default();
    for (message, want) in [
        (json!({"jsonrpc":"1.0","id":7,"method":"ping"}), json!(7)),
        (json!({"jsonrpc":"2.0","id":"abc"}), json!("abc")),
        (json!({"id":3}), json!(3)),
        (
            json!({"jsonrpc":"2.0","id":1.5,"method":"ping"}),
            Value::Null,
        ),
        (
            json!({"jsonrpc":"2.0","id":{"a":1},"method":"ping"}),
            Value::Null,
        ),
        (json!([1, 2]), Value::Null),
    ] {
        let reply = json(s.dispatch(message.clone(), &|| Ok(())).unwrap());
        assert_eq!(reply["error"]["code"], -32600, "{message}");
        assert_eq!(reply["id"], want, "{message}");
    }
}

#[test]
fn reader_replies_do_not_count_toward_the_busy_limit() {
    let input = b"{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"ping\"}\n";
    // Many queued items, but none of them requests: the request is accepted.
    let (work, _) = read_all(input.to_vec(), MAX_QUEUED_REQUESTS, 0);
    assert!(matches!(work[0], Work::Message(_)));
}

#[test]
fn duplicate_and_busy_replies_echo_only_valid_ids() {
    let input = b"{\"jsonrpc\":\"2.0\",\"id\":1.5,\"method\":\"ping\"}\n{\"jsonrpc\":\"2.0\",\"id\":1.5,\"method\":\"ping\"}\n";
    let (work, _) = read_all(input.to_vec(), 0, 0);
    assert_eq!(as_reply(&work[1])["id"], Value::Null);
    let input = b"{\"jsonrpc\":\"2.0\",\"id\":2.5,\"method\":\"ping\"}\n";
    let (work, _) = read_all(input.to_vec(), 0, MAX_QUEUED_REQUESTS);
    let busy = as_reply(&work[0]);
    assert_eq!(busy["error"]["code"], -32000);
    assert_eq!(busy["id"], Value::Null);
}

#[test]
fn cancel_and_eof_are_seen_while_the_queue_is_at_its_cap() {
    let state = Interrupts::default();
    register(&state, "1");
    let flag = state.flag("1").unwrap().unwrap();
    let (send, receive) = mpsc::channel();
    let queued = AtomicUsize::new(MAX_QUEUED_ITEMS);
    let requests = AtomicUsize::new(0);
    let input = b"{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"ping\"}\n{\"jsonrpc\":\"2.0\",\"method\":\"notifications/cancelled\",\"params\":{\"requestId\":1}}\n";
    std::thread::scope(|scope| {
        scope.spawn(|| {
            read_loop(
                std::io::Cursor::new(&input[..]),
                &state,
                &send,
                &queued,
                &requests,
            )
        });
        let start = std::time::Instant::now();
        // Cancel and EOF both land although nothing can be queued yet.
        while !(flag.load(Ordering::Relaxed) && state.closed.load(Ordering::SeqCst)) {
            assert!(
                start.elapsed() < std::time::Duration::from_secs(5),
                "reader stalled at the queue cap"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        // The writer catches up: the held request is then delivered.
        queued.store(0, Ordering::SeqCst);
    });
    drop(send);
    let work: Vec<Work> = receive.into_iter().collect();
    assert_eq!(work.len(), 1);
    assert_eq!(as_message(&work[0])["id"], 5);
}
