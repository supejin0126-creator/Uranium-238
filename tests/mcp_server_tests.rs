use std::io::{BufRead, BufReader, Cursor, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use uranium_238::mcp::json::{parse_json, JsonValue};
use uranium_238::mcp::McpServer;

fn call_rpc(server: &mut McpServer, req: &str) -> JsonValue {
    let raw = server
        .handle_message(req)
        .expect("JSON-RPC request with id must return a response");
    parse_json(&raw).expect("server response must be valid JSON")
}

fn tool_payload(resp: &JsonValue) -> (JsonValue, bool) {
    let res = resp.get("result").expect("expected result object");
    let is_err = res
        .get("isError")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    let text = match res.get("content") {
        Some(JsonValue::Array(arr)) => arr
            .first()
            .and_then(|c| c.get("text"))
            .and_then(JsonValue::as_str)
            .expect("content[0].text"),
        _ => panic!("missing content array: {resp:?}"),
    };
    let parsed = if is_err {
        JsonValue::str(text)
    } else {
        parse_json(text).expect("tool text payload must be valid JSON")
    };
    (parsed, is_err)
}

#[test]
fn mcp_initialize_ping_and_tools_list() {
    let mut srv = McpServer::new();

    let init = call_rpc(
        &mut srv,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{}}}"#,
    );
    assert_eq!(init.get("jsonrpc").and_then(JsonValue::as_str), Some("2.0"));
    assert_eq!(init.get("id").and_then(JsonValue::as_u64), Some(1));
    let info = init.get("result").and_then(|r| r.get("serverInfo")).unwrap();
    assert_eq!(info.get("name").and_then(JsonValue::as_str), Some("uranium-238"));

    // Notification without id produces no response
    assert!(srv
        .handle_message(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
        .is_none());

    let ping = call_rpc(&mut srv, r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#);
    assert!(ping.get("result").is_some());

    let list = call_rpc(&mut srv, r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#);
    let tools = match list.get("result").and_then(|r| r.get("tools")) {
        Some(JsonValue::Array(arr)) => arr,
        other => panic!("expected tools array, got {other:?}"),
    };
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|t| t.get("name").and_then(JsonValue::as_str))
        .collect();
    for expected in [
        "browser_navigate",
        "browser_snapshot",
        "browser_click",
        "browser_type",
        "browser_eval",
        "browser_metrics",
    ] {
        assert!(names.contains(&expected), "missing tool {expected} in {names:?}");
    }
}

#[test]
fn mcp_navigate_snapshot_type_click_eval_metrics_and_bfcache() {
    let mut srv = McpServer::new();

    let nav = call_rpc(
        &mut srv,
        r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"browser_navigate","arguments":{"url":"uranium://js-lab"}}}"#,
    );
    let (nav_p, is_err) = tool_payload(&nav);
    assert!(!is_err);
    assert_eq!(nav_p.get("url").and_then(JsonValue::as_str), Some("uranium://js-lab"));
    assert!(nav_p.get("dom_nodes").and_then(JsonValue::as_u64).unwrap_or(0) > 10);

    let snap = call_rpc(
        &mut srv,
        r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"browser_snapshot","arguments":{"max_nodes":100}}}"#,
    );
    let (snap_p, is_err) = tool_payload(&snap);
    assert!(!is_err);
    let interactive = match snap_p.get("interactive") {
        Some(JsonValue::Array(a)) => a,
        other => panic!("expected interactive array: {other:?}"),
    };
    assert!(!interactive.is_empty(), "js-lab must expose interactive controls");

    // Type into #todo-input and click #todo-add on uranium://js-lab
    let typed = call_rpc(
        &mut srv,
        r##"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"browser_type","arguments":{"selector_or_id":"#todo-input","text":"MCP Task"}}}"##,
    );
    let (typed_p, is_err) = tool_payload(&typed);
    assert!(!is_err, "type failed: {typed_p:?}");
    assert_eq!(typed_p.get("value").and_then(JsonValue::as_str), Some("MCP Task"));

    let clicked = call_rpc(
        &mut srv,
        r##"{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"browser_click","arguments":{"selector_or_id":"#todo-add"}}}"##,
    );
    let (click_p, is_err) = tool_payload(&clicked);
    assert!(!is_err, "click failed: {click_p:?}");

    // Evaluate ES6+ JS (class + Map + arrow) and verify DOM update
    let eval = call_rpc(
        &mut srv,
        r#"{"jsonrpc":"2.0","id":14,"method":"tools/call","params":{"name":"browser_eval","arguments":{"js_code":"class C { constructor(v){ this.v = v; } } const m = new Map([['k', new C(42)]]); `${m.get('k').v}:${document.body.innerHTML.includes('MCP Task')}`"}}}"#,
    );
    let (eval_p, is_err) = tool_payload(&eval);
    assert!(!is_err);
    assert_eq!(eval_p.get("ok").and_then(JsonValue::as_bool), Some(true));
    assert_eq!(eval_p.get("value").and_then(JsonValue::as_str), Some("42:true"));

    // Metrics
    let metrics = call_rpc(
        &mut srv,
        r#"{"jsonrpc":"2.0","id":15,"method":"tools/call","params":{"name":"browser_metrics","arguments":{}}}"#,
    );
    let (m_p, is_err) = tool_payload(&metrics);
    assert!(!is_err);
    assert!(m_p.get("dom_nodes").and_then(JsonValue::as_u64).unwrap_or(0) > 10);
    assert!(m_p.get("total_us").is_some());
    assert!(m_p.get("total_ms").is_some());

    // BFCache back/forward round-trip
    let _ = call_rpc(
        &mut srv,
        r#"{"jsonrpc":"2.0","id":16,"method":"tools/call","params":{"name":"browser_navigate","arguments":{"url":"uranium://arch"}}}"#,
    );
    let back = call_rpc(
        &mut srv,
        r#"{"jsonrpc":"2.0","id":17,"method":"tools/call","params":{"name":"browser_navigate","arguments":{"action":"back"}}}"#,
    );
    let (back_p, is_err) = tool_payload(&back);
    assert!(!is_err);
    assert_eq!(back_p.get("url").and_then(JsonValue::as_str), Some("uranium://js-lab"));
    assert_eq!(back_p.get("can_go_forward").and_then(JsonValue::as_bool), Some(true));
}

#[test]
fn mcp_http_form_submit_cache_and_security_block() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local test server");
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let handle = thread::spawn(move || {
        for _ in 0..3 {
            let Ok((mut stream, _)) = listener.accept() else { break };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut req_line = String::new();
            let _ = reader.read_line(&mut req_line);
            let mut hdr = String::new();
            loop {
                hdr.clear();
                if reader.read_line(&mut hdr).unwrap_or(0) == 0 || hdr.trim().is_empty() {
                    break;
                }
            }
            let path = req_line.split_whitespace().nth(1).unwrap_or("/");
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let body = if path.starts_with("/search") {
                format!("<!DOCTYPE html><html><head><title>Result</title></head><body><h1 id=\"res\">{path}</h1></body></html>")
            } else {
                r#"<!DOCTYPE html><html><head><title>Home</title></head><body>
                    <form action="/search" method="GET">
                      <input id="q" name="q" type="text" value="old">
                      <button id="go" type="submit">Search</button>
                    </form>
                    <a id="evil" href="uranium://welcome">BlockedInternal</a>
                </body></html>"#.to_owned()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: max-age=120\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
            if path.starts_with("/search") {
                break;
            }
        }
    });

    let base_url = format!("http://{addr}/");
    let mut srv = McpServer::new();
    let nav_req = format!(
        r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"browser_navigate","arguments":{{"url":"{base_url}"}}}}}}"#
    );
    let (nav1, err1) = tool_payload(&call_rpc(&mut srv, &nav_req));
    assert!(!err1);
    assert_eq!(nav1.get("title").and_then(JsonValue::as_str), Some("Home"));
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Re-navigating the same max-age URL hits HTTP cache without touching server
    let (_, err2) = tool_payload(&call_rpc(&mut srv, &nav_req));
    assert!(!err2);
    assert_eq!(hits.load(Ordering::SeqCst), 1, "HTTP Cache-Control max-age must serve from cache");

    // Security boundary: http:// page must not click into uranium://
    let (evil_p, evil_err) = tool_payload(&call_rpc(
        &mut srv,
        r##"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"browser_click","arguments":{"selector_or_id":"#evil"}}}"##,
    ));
    assert!(evil_err, "http -> uranium:// click must be blocked: {evil_p:?}");

    // Type + submit GET form navigates to /search?q=rust
    let (sub_p, sub_err) = tool_payload(&call_rpc(
        &mut srv,
        r##"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"browser_type","arguments":{"selector_or_id":"#q","text":"rust","submit":true}}}"##,
    ));
    assert!(!sub_err, "form submit failed: {sub_p:?}");
    assert_eq!(sub_p.get("submitted").and_then(JsonValue::as_bool), Some(true));
    assert!(sub_p
        .get("url")
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .contains("/search?q=rust"));
    let _ = handle.join();
}

#[test]
fn mcp_stdio_framing_and_error_codes() {
    let mut srv = McpServer::new();
    let framed_body = r#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#;
    let input = format!(
        "not json\n\
         {{\"jsonrpc\":\"2.0\",\"id\":8,\"method\":\"unknown/method\"}}\n\
         {{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"tools/call\",\"params\":{{\"name\":\"browser_click\",\"arguments\":{{}}}}}}\n\
         Content-Length: {}\r\n\r\n{}",
        framed_body.len(),
        framed_body
    );
    let mut out = Vec::new();
    srv.run_io(Cursor::new(input.as_bytes()), &mut out)
        .expect("run_io succeeds");
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("-32700"), "missing parse error: {text}");
    assert!(text.contains("-32601"), "missing method not found: {text}");
    assert!(text.contains("-32602"), "missing invalid params: {text}");
    assert!(text.contains("Content-Length:"), "missing framed response: {text}");
}
