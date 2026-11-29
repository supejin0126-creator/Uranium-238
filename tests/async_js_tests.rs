use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use uranium_238::engine::DisplayCommand;
use uranium_238::shell::{BrowserShell, CHROME_TOP_HEIGHT};
use uranium_238::storage::BrowserStorage;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("uranium_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ParsedRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

fn read_http_request(stream: &mut TcpStream) -> Option<ParsedRequest> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 512];
    let mut header_end = None;
    while header_end.is_none() && buf.len() < 32_768 {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                header_end = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4);
            }
            Err(_) => break,
        }
    }
    let head_end = header_end?;
    let head_str = String::from_utf8_lossy(&buf[..head_end]);
    let mut lines = head_str.lines();
    let req_line = lines.next()?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();

    let mut headers = Vec::new();
    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                content_len = val.parse().unwrap_or(0);
            }
            headers.push((key, val));
        }
    }

    while buf.len() < head_end + content_len {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    let body_end = (head_end + content_len).min(buf.len());
    let body = String::from_utf8_lossy(&buf[head_end..body_end]).to_string();
    Some(ParsedRequest {
        method,
        path,
        headers,
        body,
    })
}

fn send_http_response(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn spawn_test_server<F>(handler: F) -> (String, Arc<AtomicBool>, thread::JoinHandle<()>)
where
    F: Fn(&ParsedRequest) -> (&'static str, &'static str, String) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback server");
    let _ = listener.set_nonblocking(true);
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let handle = thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    if let Some(req) = read_http_request(&mut stream) {
                        let (status, ctype, body) = handler(&req);
                        send_http_response(&mut stream, status, ctype, &body);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(_) => break,
            }
        }
    });
    (base_url, stop, handle)
}

fn frame_contains_text(shell: &BrowserShell, needle: &str) -> bool {
    shell.build_frame_commands().into_iter().any(|cmd| match cmd {
        DisplayCommand::Text { text, .. } => text.contains(needle),
        _ => false,
    })
}

fn find_rendered_text_center(shell: &BrowserShell, needle: &str, min_y: f32, max_y: f32) -> (f32, f32) {
    shell
        .build_frame_commands()
        .into_iter()
        .find_map(|cmd| match cmd {
            DisplayCommand::Text { rect, text, .. }
                if rect.y >= min_y && rect.y < max_y && text.contains(needle) =>
            {
                Some((rect.x + rect.width * 0.5, rect.y + rect.height * 0.5))
            }
            _ => None,
        })
        .unwrap_or_else(|| {
            panic!("rendered text containing {needle:?} in y=[{min_y}, {max_y}) not found")
        })
}

fn path_to_file_url(path: &Path) -> String {
    let norm = path.to_string_lossy().replace('\\', "/");
    if norm.starts_with('/') {
        format!("file://{norm}")
    } else {
        format!("file:///{norm}")
    }
}

fn wait_until_rendered(shell: &mut BrowserShell, needle: &str, timeout: Duration) {
    let start = Instant::now();
    while start.elapsed() < timeout {
        shell.pump_js_and_network(0);
        if !shell.active().is_loading && frame_contains_text(shell, needle) {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for rendered text {needle:?}");
}

#[test]
fn external_script_src_and_defer_order_and_dcl_both_sync_and_async() {
    let (base_url, stop, server) = spawn_test_server(|req| match req.path.as_str() {
        "/page.html" => (
            "200 OK",
            "text/html; charset=utf-8",
            r#"<!DOCTYPE html><html><head><title>Script Order</title>
              <script src="/head.js"></script>
              <script defer src="/later.js"></script>
            </head><body>
              <p id="order">INIT</p>
              <script>window.order.push("inline");</script>
              <script>
                document.addEventListener("DOMContentLoaded", () => {
                  window.order.push("dcl");
                  document.getElementById("order").textContent = window.order.join(">");
                });
              </script>
            </body></html>"#
                .to_string(),
        ),
        "/head.js" => (
            "200 OK",
            "application/javascript; charset=utf-8",
            r#"window.order = ["head"];"#.to_string(),
        ),
        "/later.js" => (
            "200 OK",
            "application/javascript; charset=utf-8",
            r#"window.order.push("defer");"#.to_string(),
        ),
        _ => ("404 Not Found", "text/plain", "missing".to_string()),
    });

    // 1. Synchronous load path
    let dir = TempDirGuard::new("async_js_scripts");
    let storage = BrowserStorage::open_in(dir.0.clone());
    let mut sync_shell =
        BrowserShell::with_storage(&format!("{base_url}/page.html"), 1280.0, 800.0, storage);
    assert!(
        frame_contains_text(&sync_shell, "head>inline>defer>dcl"),
        "expected script execution order head>inline>defer>dcl on sync load"
    );
    assert!(
        sync_shell
            .network_log
            .iter()
            .filter(|e| e.kind == "script" && e.status == 200)
            .count()
            >= 2,
        "DevTools network log must record both external script fetches with kind='script'"
    );

    // 2. Async NetWorkerPool load path
    sync_shell.network_log.clear();
    sync_shell.enable_async_network(None);
    sync_shell.navigate_or_async(&format!("{base_url}/page.html"));
    wait_until_rendered(&mut sync_shell, "head>inline>defer>dcl", Duration::from_secs(3));
    assert!(
        sync_shell
            .network_log
            .iter()
            .any(|e| e.kind == "script" && e.url.ends_with("/head.js") && e.status == 200),
        "Async NetWorkerPool must log external script fetch"
    );

    stop.store(true, Ordering::Relaxed);
    let _ = server.join();
}

#[test]
fn fetch_get_post_headers_404_and_invalid_json_via_async_worker() {
    let (base_url, stop, server) = spawn_test_server(|req| match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/index.html") => (
            "200 OK",
            "text/html; charset=utf-8",
            r#"<!DOCTYPE html><html><head><title>Fetch E2E</title></head><body>
              <div id="res">LOADING</div>
              <script>
                async function runAll() {
                  const [rGet, rPost, rMiss] = await Promise.all([
                    fetch("/api/get"),
                    fetch("/api/post", {
                      method: "POST",
                      headers: { "X-Custom": "alpha", "Content-Type": "application/json" },
                      body: '{"hi":1}'
                    }),
                    fetch("/api/missing")
                  ]);
                  const jGet = await rGet.json();
                  const tPost = await rPost.text();
                  const missTag = (!rMiss.ok && rMiss.status === 404) ? "404_FALSE" : "404_BAD";
                  let badJsonTag = "NO_ERR";
                  try {
                    const rBad = await fetch("/api/bad-json");
                    await rBad.json();
                  } catch (e) {
                    badJsonTag = "BAD_JSON_CAUGHT";
                  }
                  document.getElementById("res").textContent =
                    jGet.msg + "|" + tPost + "|" + missTag + "|" + badJsonTag;
                }
                runAll();
              </script>
            </body></html>"#
                .to_string(),
        ),
        ("GET", "/api/get") => (
            "200 OK",
            "application/json; charset=utf-8",
            r#"{"msg":"GET_OK"}"#.to_string(),
        ),
        ("POST", "/api/post") => {
            let has_header = req
                .headers
                .iter()
                .any(|(k, v)| k == "x-custom" && v == "alpha");
            if has_header && req.body == r#"{"hi":1}"# {
                ("200 OK", "text/plain", "POST_OK".to_string())
            } else {
                ("400 Bad Request", "text/plain", "POST_MISMATCH".to_string())
            }
        }
        ("GET", "/api/missing") => ("404 Not Found", "text/plain", "nope".to_string()),
        ("GET", "/api/bad-json") => ("200 OK", "application/json", "not-json{".to_string()),
        _ => ("404 Not Found", "text/plain", "unknown".to_string()),
    });

    let dir = TempDirGuard::new("async_js_fetch");
    let mut shell =
        BrowserShell::with_storage("uranium://blank", 1280.0, 800.0, BrowserStorage::open_in(dir.0.clone()));
    shell.enable_async_network(None);
    shell.navigate_or_async(&format!("{base_url}/index.html"));

    wait_until_rendered(
        &mut shell,
        "GET_OK|POST_OK|404_FALSE|BAD_JSON_CAUGHT",
        Duration::from_secs(4),
    );
    assert!(
        shell
            .network_log
            .iter()
            .filter(|e| e.kind == "fetch")
            .count()
            >= 4,
        "DevTools network log must record all JS fetch() requests with kind='fetch'"
    );

    stop.store(true, Ordering::Relaxed);
    let _ = server.join();
}

#[test]
fn security_policy_blocks_http_access_to_file_and_uranium() {
    let dir = TempDirGuard::new("async_js_sec");
    let secret_js = dir.0.join("secret.js");
    let secret_json = dir.0.join("secret.json");
    fs::write(&secret_js, r#"window.pwnedScript = "PWNED";"#).expect("write secret.js");
    fs::write(&secret_json, r#"{"secret":42}"#).expect("write secret.json");

    let secret_js_url = path_to_file_url(&secret_js);
    let secret_json_url = path_to_file_url(&secret_json);

    let html_body = format!(
        r#"<!DOCTYPE html><html><body>
          <div id="sec-out">PENDING</div>
          <script>window.pwnedScript = false;</script>
          <script src="{secret_js_url}"></script>
          <script>
            async function verifySecurity() {{
              const scriptTag = window.pwnedScript ? "SCRIPT_LEAKED" : "SCRIPT_SAFE";
              let fileTag = "FILE_LEAKED";
              try {{
                const r = await fetch("{secret_json_url}");
                if (!r.ok) fileTag = "FETCH_FILE_BLOCKED";
              }} catch (_) {{
                fileTag = "FETCH_FILE_BLOCKED";
              }}
              let uraniumTag = "URANIUM_LEAKED";
              try {{
                const r2 = await fetch("uranium://api/stats.json");
                if (!r2.ok) uraniumTag = "FETCH_URANIUM_BLOCKED";
              }} catch (_) {{
                uraniumTag = "FETCH_URANIUM_BLOCKED";
              }}
              document.getElementById("sec-out").textContent =
                scriptTag + "|" + fileTag + "|" + uraniumTag;
            }}
            verifySecurity();
          </script>
        </body></html>"#
    );

    let (base_url, stop, server) = spawn_test_server(move |_| {
        ("200 OK", "text/html; charset=utf-8", html_body.clone())
    });

    let mut shell = BrowserShell::new(&format!("{base_url}/sec"), 1280.0, 800.0);
    shell.pump_js_and_network(50);

    assert!(
        frame_contains_text(&shell, "SCRIPT_SAFE|FETCH_FILE_BLOCKED|FETCH_URANIUM_BLOCKED"),
        "http:// page must be prevented from loading file:// <script> or fetching file:///uranium://"
    );
    assert!(
        shell
            .network_log
            .iter()
            .any(|e| e.kind == "script" && e.status == 0 && e.error.is_some()),
        "blocked <script src='file://'> must appear in network log with error"
    );
    assert!(
        shell
            .network_log
            .iter()
            .any(|e| e.kind == "fetch" && e.status == 0 && e.error.is_some()),
        "blocked fetch() must appear in network log with error"
    );

    stop.store(true, Ordering::Relaxed);
    let _ = server.join();
}

#[test]
fn timers_clear_timeout_set_interval_and_raf_step_deterministically() {
    let dir = TempDirGuard::new("async_js_timers");
    let page = dir.0.join("timers.html");
    fs::write(
        &page,
        r#"<!DOCTYPE html><html><body>
          <div id="t-out">START</div>
          <script>
            let cancelledFired = false;
            const cancelId = setTimeout(() => { cancelledFired = true; }, 20);
            clearTimeout(cancelId);

            let ticks = 0;
            let rafs = 0;
            let ivId = 0;
            function updateOut() {
              document.getElementById("t-out").textContent =
                "TICKS=" + ticks + "|RAF=" + rafs + "|CANCELLED=" + cancelledFired;
            }
            ivId = setInterval(() => {
              ticks = ticks + 1;
              if (ticks >= 3) clearInterval(ivId);
              updateOut();
            }, 30);
            requestAnimationFrame(() => {
              rafs = rafs + 1;
              updateOut();
            });
          </script>
        </body></html>"#,
    )
    .expect("write timers.html");

    let mut shell = BrowserShell::new(&path_to_file_url(&page), 1280.0, 800.0);
    assert!(shell.next_js_wakeup_ms().is_some());

    // Advance 18ms -> rAF fires (>= 16ms), cancelled timeout must NOT fire, interval (< 30ms) has not fired yet
    shell.pump_js_and_network(18);
    assert!(frame_contains_text(&shell, "TICKS=0|RAF=1|CANCELLED=false"));

    // Advance in virtual steps until self-clearing setInterval hits 3 ticks
    for _ in 0..5 {
        shell.pump_js_and_network(35);
    }
    assert!(frame_contains_text(&shell, "TICKS=3|RAF=1|CANCELLED=false"));

    // One more advance: cancelled timer never ran and self-cleared interval stays at 3
    shell.pump_js_and_network(100);
    assert!(frame_contains_text(&shell, "TICKS=3|RAF=1|CANCELLED=false"));
}

#[test]
fn async_lab_e2e_geometry_scroll_and_static_zero_overhead() {
    // 1. Zero JS overhead invariant on static built-in pages
    let welcome = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    assert!(
        !welcome.active().doc.has_pending_js_work(),
        "static uranium://welcome must have zero pending JS work"
    );
    assert!(welcome.next_js_wakeup_ms().is_none());

    // 2. Built-in uranium://async-lab end-to-end
    let mut shell = BrowserShell::new("uranium://async-lab", 1280.0, 800.0);
    shell.pump_js_and_network(50);

    assert!(frame_contains_text(&shell, "Helper loaded=true"));
    assert!(frame_contains_text(&shell, "Order=sync-ext>inline-1"));
    assert!(frame_contains_text(
        &shell,
        "DOMContentLoaded: fired (order=sync-ext>inline-1>dcl)"
    ));
    assert!(frame_contains_text(&shell, "Engine: Uranium-238 Async Rust JS VM"));
    assert!(frame_contains_text(&shell, "Status: operational"));
    assert!(frame_contains_text(&shell, "rAF frames:"));

    assert!(
        shell
            .network_log
            .iter()
            .any(|e| e.kind == "script" && e.url == "uranium://async-helper.js" && e.status == 200)
    );
    assert!(
        shell
            .network_log
            .iter()
            .any(|e| e.kind == "fetch" && e.url == "uranium://api/stats.json" && e.status == 200)
    );

    // 3. getBoundingClientRect() + scrollIntoView() syncing shell scroll_y
    let (mx, my) = find_rendered_text_center(&shell, "Measure Hero Rect", CHROME_TOP_HEIGHT, 800.0);
    shell.handle_click(mx, my);
    assert!(
        frame_contains_text(&shell, "target rect x="),
        "Measure Hero Rect click must populate getBoundingClientRect metrics"
    );

    assert_eq!(shell.active().scroll_y, 0.0);
    let (sx, sy) = find_rendered_text_center(&shell, "Scroll to Anchor", CHROME_TOP_HEIGHT, 800.0);
    shell.handle_click(sx, sy);
    assert!(
        shell.active().scroll_y > 0.0,
        "Scroll to Anchor click (scrollIntoView) must advance BrowserShell scroll_y"
    );
}
