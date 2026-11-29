use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::thread;

use uranium_238::engine::{ConsoleLevel, DisplayCommand};
use uranium_238::shell::{BrowserShell, DevToolsTab, KeyAction, CHROME_TOP_HEIGHT};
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

fn read_http_request_line(stream: &mut std::net::TcpStream) -> String {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 512];
    while let Ok(n) = stream.read(&mut chunk) {
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() >= 8192 {
            break;
        }
    }
    String::from_utf8_lossy(&buf)
        .lines()
        .next()
        .unwrap_or("")
        .to_string()
}

fn send_http_html(stream: &mut std::net::TcpStream, html: &str) {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        html.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(html.as_bytes());
    let _ = stream.flush();
}

fn collect_frame_texts(shell: &BrowserShell) -> Vec<String> {
    shell
        .build_frame_commands()
        .into_iter()
        .filter_map(|cmd| match cmd {
            DisplayCommand::Text { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

fn find_rendered_text_center(
    shell: &BrowserShell,
    needle: &str,
    min_y: f32,
    max_y: f32,
) -> (f32, f32) {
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

#[test]
fn inline_script_dom_mutation_create_element_style_and_class_list() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind js dom server");
    let addr = listener.local_addr().unwrap();

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = read_http_request_line(&mut stream);
        let html = r##"<!DOCTYPE html><html><head><title>Initial</title>
        <style>.hidden { display: none; } .highlight { color: #10b981; }</style>
        </head><body>
          <h1 id="heading">Before JS</h1>
          <div id="secret" class="hidden">HiddenAtFirst</div>
          <div id="list"></div>
          <script>
            document.title = "JS_DOM_READY";
            const h = document.getElementById("heading");
            const nums = [1, 2, 3, 4].filter(n => n % 2 === 0).map(n => n * 10);
            h.textContent = `EvenSum=${nums[0] + nums[1]}`;
            h.style.color = "#38bdf8";

            const sec = document.querySelector("#secret");
            sec.classList.remove("hidden");
            sec.classList.add("highlight");
            sec.dataset.mode = "revealed";

            const list = document.getElementById("list");
            for (const label of ["AlphaItem", "BetaItem"]) {
              const p = document.createElement("p");
              p.textContent = label + ":" + sec.dataset.mode;
              list.appendChild(p);
            }
            console.log("dom initialized", nums.join(","));
            console.warn("sample warning");
          </script>
        </body></html>"##;
        send_http_html(&mut stream, html);
    });

    let shell = BrowserShell::new(&format!("http://{addr}/"), 1024.0, 768.0);
    server.join().unwrap();

    assert_eq!(shell.active().title, "JS_DOM_READY");
    let texts = collect_frame_texts(&shell);
    assert!(texts.iter().any(|t| t.contains("EvenSum=60")));
    assert!(texts.iter().any(|t| t.contains("HiddenAtFirst")));
    assert!(texts.iter().any(|t| t.contains("AlphaItem:revealed")));
    assert!(texts.iter().any(|t| t.contains("BetaItem:revealed")));

    let logs = shell.active().doc.console_logs();
    assert!(logs
        .iter()
        .any(|e| e.level == ConsoleLevel::Log && e.message.contains("20,40")));
    assert!(logs
        .iter()
        .any(|e| e.level == ConsoleLevel::Warn && e.message.contains("sample warning")));
}

#[test]
fn js_click_input_change_and_submit_prevent_default_events() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind js event server");
    let addr = listener.local_addr().unwrap();

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = read_http_request_line(&mut stream);
        let html = r#"<!DOCTYPE html><html><head><title>Events</title></head><body>
          <p><button id="inc" type="button">BumpBtn</button></p>
          <p id="cnt">COUNT=0</p>
          <p><input id="name-in" type="text" value="" /></p>
          <p id="echo">ECHO=</p>
          <p><input id="chk" type="checkbox" /> ToggleBox</p>
          <p id="chk-out">CHK=OFF</p>
          <form id="f" action="/should-not-navigate">
            <button id="sub-btn" type="submit">SubmitIntercept</button>
          </form>
          <p id="form-out">FORM=IDLE</p>
          <p><a id="nav-link" href="/should-not-navigate">BlockedAnchor</a></p>
          <p id="link-out">LINK=IDLE</p>
          <script>
            let c = 0;
            document.getElementById("inc").addEventListener("click", () => {
              c += 1;
              document.getElementById("cnt").textContent = "COUNT=" + c;
            });
            const inp = document.getElementById("name-in");
            inp.addEventListener("input", () => {
              document.getElementById("echo").textContent = "ECHO=" + inp.value;
            });
            const chk = document.getElementById("chk");
            chk.addEventListener("change", () => {
              document.getElementById("chk-out").textContent = chk.checked ? "CHK=ON" : "CHK=OFF";
            });
            document.getElementById("f").addEventListener("submit", (ev) => {
              ev.preventDefault();
              document.getElementById("form-out").textContent = "FORM=INTERCEPTED";
            });
            document.getElementById("nav-link").addEventListener("click", (ev) => {
              ev.preventDefault();
              document.getElementById("link-out").textContent = "LINK=INTERCEPTED";
            });
          </script>
        </body></html>"#;
        send_http_html(&mut stream, html);
    });

    let page_url = format!("http://{addr}/events");
    let mut shell = BrowserShell::new(&page_url, 1024.0, 768.0);
    server.join().unwrap();

    // 1. Click button listener
    let (bx, by) = find_rendered_text_center(&shell, "BumpBtn", CHROME_TOP_HEIGHT, 768.0);
    shell.handle_click(bx, by);
    assert!(collect_frame_texts(&shell).iter().any(|t| t.contains("COUNT=1")));

    // 2. Focus input via Tab (BumpBtn -> #name-in) and type text to fire "input" listener
    shell.handle_key_action(KeyAction::FocusNext);
    shell.handle_text_input("FastJS");
    assert!(collect_frame_texts(&shell).iter().any(|t| t.contains("ECHO=FastJS")));

    // 3. Focus checkbox via Tab and press Space to fire "change" listener
    shell.handle_key_action(KeyAction::FocusNext);
    shell.handle_key_action(KeyAction::ActivateFocused);
    assert!(collect_frame_texts(&shell).iter().any(|t| t.contains("CHK=ON")));

    // 4. Click submit button -> "submit" listener calls ev.preventDefault()
    let (sx, sy) = find_rendered_text_center(&shell, "SubmitIntercept", CHROME_TOP_HEIGHT, 768.0);
    shell.handle_click(sx, sy);
    assert_eq!(shell.active().url, page_url);
    assert!(collect_frame_texts(&shell)
        .iter()
        .any(|t| t.contains("FORM=INTERCEPTED")));

    // 5. Click anchor -> "click" listener calls ev.preventDefault()
    let (lx, ly) = find_rendered_text_center(&shell, "BlockedAnchor", CHROME_TOP_HEIGHT, 768.0);
    shell.handle_click(lx, ly);
    assert_eq!(shell.active().url, page_url);
    assert!(collect_frame_texts(&shell)
        .iter()
        .any(|t| t.contains("LINK=INTERCEPTED")));
}

#[test]
fn js_web_storage_local_and_session_persistence_across_navigation_and_reopen() {
    let dir = TempDirGuard::new("js_web_storage");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind js storage server");
    let addr = listener.local_addr().unwrap();

    let server = thread::spawn(move || {
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().expect("accept");
            let req = read_http_request_line(&mut stream);
            if req.contains("GET /write") {
                let html = r#"<!DOCTYPE html><html><body>
                  <script>
                    localStorage.setItem("user", "supejin");
                    sessionStorage.setItem("ephemeral", "tab_only");
                  </script>
                  <p>WROTE_STORAGE</p>
                </body></html>"#;
                send_http_html(&mut stream, html);
            } else {
                let html = r#"<!DOCTYPE html><html><body>
                  <p id="out"></p>
                  <script>
                    const u = localStorage.getItem("user") || "none";
                    const s = sessionStorage.getItem("ephemeral") || "none";
                    document.getElementById("out").textContent = `READ:${u}:${s}`;
                  </script>
                </body></html>"#;
                send_http_html(&mut stream, html);
            }
        }
    });

    let base = format!("http://{addr}");
    let storage = BrowserStorage::open_in(dir.0.clone());
    let mut shell = BrowserShell::with_storage(&format!("{base}/write"), 1024.0, 768.0, storage);
    assert_eq!(shell.storage.get_local(&base, "user"), Some("supejin"));
    assert_eq!(shell.get_session_storage(&base, "ephemeral"), Some("tab_only"));

    // Navigate same tab to /read -> both localStorage and sessionStorage are visible to JS.
    shell.navigate(&format!("{base}/read"));
    assert!(collect_frame_texts(&shell)
        .iter()
        .any(|t| t.contains("READ:supejin:tab_only")));

    // Reopen fresh BrowserStorage from disk -> localStorage persists, sessionStorage is fresh.
    drop(shell);
    let reopened = BrowserStorage::open_in(dir.0.clone());
    let shell2 = BrowserShell::with_storage(&format!("{base}/read"), 1024.0, 768.0, reopened);
    server.join().unwrap();
    assert!(collect_frame_texts(&shell2)
        .iter()
        .any(|t| t.contains("READ:supejin:none")));
}

#[test]
fn js_infinite_loop_and_recursion_halt_safely_within_step_budget() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loop cap server");
    let addr = listener.local_addr().unwrap();

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = read_http_request_line(&mut stream);
        let html = r#"<!DOCTYPE html><html><body>
          <script>while (true) {}</script>
          <script>function recurse() { return recurse(); } recurse();</script>
          <p>SURVIVED_RUNAWAY_SCRIPTS</p>
        </body></html>"#;
        send_http_html(&mut stream, html);
    });

    let shell = BrowserShell::new(&format!("http://{addr}/loop"), 1024.0, 768.0);
    server.join().unwrap();

    assert!(collect_frame_texts(&shell)
        .iter()
        .any(|t| t.contains("SURVIVED_RUNAWAY_SCRIPTS")));
    assert!(shell
        .active()
        .doc
        .console_logs()
        .iter()
        .any(|e| e.level == ConsoleLevel::Error));
}

#[test]
fn builtin_js_lab_and_devtools_console_repl_live_evaluation() {
    let mut shell = BrowserShell::new("uranium://js-lab", 1280.0, 800.0);
    let initial_texts = collect_frame_texts(&shell);
    assert!(initial_texts
        .iter()
        .any(|t| t.contains("Arena DOM zero-copy parse")));
    assert!(!shell.active().doc.console_logs().is_empty());

    // Click "+1" button in Reactive Counter
    let (inc_x, inc_y) = find_rendered_text_center(&shell, "+1", CHROME_TOP_HEIGHT, 800.0);
    shell.handle_click(inc_x, inc_y);
    assert_eq!(
        shell.storage.get_local("uranium://js-lab", "js_lab_count"),
        Some("1")
    );

    // Open F12 DevTools, switch to Console tab, and evaluate JS live in the REPL
    shell.handle_key_action(KeyAction::ToggleDevTools);
    let panel = shell.devtools_panel_rect().expect("devtools panel open");
    shell.handle_click(panel.x + 240.0, panel.y + 10.0);
    assert_eq!(shell.devtools.active_tab, DevToolsTab::Console);
    assert!(shell.devtools.console_focused);

    shell.handle_text_input("updateCounter(4, false); document.title = 'REPL_OK'; 20 + 22");
    shell.handle_key_action(KeyAction::Enter);

    assert_eq!(shell.active().title, "REPL_OK");
    assert_eq!(
        shell.storage.get_local("uranium://js-lab", "js_lab_count"),
        Some("5")
    );
    let after_repl_texts = collect_frame_texts(&shell);
    assert!(after_repl_texts.iter().any(|t| t.contains("42")));

    // Click Console "Clear" button
    let (cx, cy) = find_rendered_text_center(&shell, "Clear", panel.y + 25.0, panel.y + 90.0);
    shell.handle_click(cx, cy);
    assert!(shell.active().doc.console_logs().is_empty());
    assert!(shell.devtools.console_results.is_empty());
}
