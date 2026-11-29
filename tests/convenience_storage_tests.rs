use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::thread;

use uranium_238::engine::DisplayCommand;
use uranium_238::net::normalize_url;
use uranium_238::shell::{
    BrowserShell, DevToolsTab, KeyAction, ShellAction, BOOKMARK_BAR_HEIGHT, CHROME_TOP_HEIGHT,
};
use uranium_238::storage::{origin_for_url, BrowserStorage, DownloadStatus};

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
    let text = String::from_utf8_lossy(&buf);
    text.lines().next().unwrap_or("").to_string()
}

fn send_http(stream: &mut std::net::TcpStream, status: &str, headers: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

#[test]
fn local_and_session_storage_origin_scoping_persistence_and_devtools_clear() {
    let dir = TempDirGuard::new("conv_web_storage");
    let storage = BrowserStorage::open_in(dir.0.clone());
    let mut shell = BrowserShell::with_storage(
        "https://alpha.example:8443/home",
        1280.0,
        800.0,
        storage,
    );

    assert_eq!(origin_for_url("https://alpha.example:8443/home"), "https://alpha.example:8443");
    shell.storage.set_local("https://alpha.example:8443", "theme", "dark");
    shell.storage.set_local("https://alpha.example:8443", "lang", "ko");
    shell.storage.set_local("https://beta.example/x", "theme", "light");

    assert_eq!(
        shell.storage.get_local("https://alpha.example:8443/other", "theme"),
        Some("dark")
    );
    assert_eq!(
        shell.storage.get_local("https://beta.example/y", "theme"),
        Some("light")
    );

    // Per-tab sessionStorage is isolated across tabs and dropped when closed.
    shell.set_session_storage("https://alpha.example:8443", "draft", "tab0_text");
    shell.new_tab("https://alpha.example:8443/compose");
    assert_eq!(
        shell.get_session_storage("https://alpha.example:8443", "draft"),
        None
    );
    shell.set_session_storage("https://alpha.example:8443", "draft", "tab1_text");
    shell.close_tab(1);
    assert_eq!(
        shell.get_session_storage("https://alpha.example:8443", "draft"),
        Some("tab0_text")
    );

    // Open DevTools Storage tab and click "Clear Storage" for the active origin.
    shell.handle_key_action(KeyAction::ToggleDevTools);
    let panel = shell.devtools_panel_rect().expect("devtools panel open");
    shell.handle_click(panel.x + 180.0, panel.y + 10.0);
    assert_eq!(shell.devtools.active_tab, DevToolsTab::Storage);

    let (cx, cy) = find_rendered_text_center(&shell, "Clear Storage", panel.y, panel.y + panel.height);
    shell.handle_click(cx, cy);

    assert_eq!(
        shell.storage.get_local("https://alpha.example:8443", "theme"),
        None
    );
    assert_eq!(
        shell.get_session_storage("https://alpha.example:8443", "draft"),
        None
    );
    // Unrelated origin persists cleanly.
    assert_eq!(
        shell.storage.get_local("https://beta.example", "theme"),
        Some("light")
    );

    // Verify disk persistence on reopen + uranium://storage rendering.
    drop(shell);
    let reopened = BrowserStorage::open_in(dir.0.clone());
    assert_eq!(reopened.get_local("https://alpha.example:8443", "theme"), None);
    assert_eq!(reopened.get_local("https://beta.example", "theme"), Some("light"));

    let shell2 = BrowserShell::with_storage("uranium://storage", 1280.0, 800.0, reopened);
    let has_beta = shell2.build_frame_commands().into_iter().any(|c| match c {
        DisplayCommand::Text { text, .. } => text.contains("https://beta.example"),
        _ => false,
    });
    assert!(has_beta, "uranium://storage should display persisted origins");
}

#[test]
fn bookmarks_bar_toggle_layout_shift_and_pill_navigation() {
    let mut shell = BrowserShell::new("uranium://lab", 1280.0, 800.0);
    assert!(!shell.show_bookmarks_bar);
    assert_eq!(shell.page_viewport_rect().y, CHROME_TOP_HEIGHT);

    // Bookmark uranium://lab then go to welcome.
    assert!(shell.toggle_bookmark_active());
    shell.navigate("uranium://welcome");
    assert_eq!(shell.active().url, "uranium://welcome");

    // Ctrl+Shift+B shows Bookmarks Bar and shifts page viewport down.
    assert_eq!(
        shell.handle_key_action(KeyAction::ToggleBookmarksBar),
        ShellAction::Redraw
    );
    assert!(shell.show_bookmarks_bar);
    assert_eq!(
        shell.page_viewport_rect().y,
        CHROME_TOP_HEIGHT + BOOKMARK_BAR_HEIGHT
    );

    // Click rendered pill in bookmarks bar strip to navigate back to uranium://lab.
    let (px, py) = find_rendered_text_center(
        &shell,
        "Uranium-238",
        CHROME_TOP_HEIGHT,
        CHROME_TOP_HEIGHT + BOOKMARK_BAR_HEIGHT,
    );
    shell.handle_click(px, py);
    assert_eq!(shell.active().url, "uranium://lab");

    // Clicking Chrome "Bar" button hides bookmarks bar cleanly.
    let (bx, by) = find_rendered_text_center(&shell, "Bar", 34.0, CHROME_TOP_HEIGHT);
    shell.handle_click(bx, by);
    assert!(!shell.show_bookmarks_bar);
    assert_eq!(shell.page_viewport_rect().y, CHROME_TOP_HEIGHT);
}

#[test]
fn keyboard_tab_focus_navigation_auto_scroll_space_and_enter() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind form focus server");
    let addr = listener.local_addr().unwrap();

    let server = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept");
            let req = read_http_request_line(&mut stream);
            if req.contains("GET /submit") {
                let verified = req.contains("agree=yes");
                let body = if verified {
                    b"<!DOCTYPE html><html><title>Submitted</title><body><p>AGREE_CONFIRMED</p></body></html>".as_slice()
                } else {
                    b"<!DOCTYPE html><html><title>Missing</title><body><p>AGREE_MISSING</p></body></html>".as_slice()
                };
                send_http(&mut stream, "200 OK", "Content-Type: text/html; charset=utf-8\r\n", body);
            } else {
                let body = b"<!DOCTYPE html><html><title>Tall Form</title><body>\
                    <div style=\"height: 850px;\">Spacer</div>\
                    <form action=\"/submit\">\
                    <label><input type=\"checkbox\" name=\"agree\" value=\"yes\"> Agree</label>\
                    <button type=\"submit\">Submit Form</button>\
                    </form></body></html>";
                send_http(&mut stream, "200 OK", "Content-Type: text/html; charset=utf-8\r\n", body);
            }
        }
    });

    let base_url = format!("http://{addr}");
    let mut shell = BrowserShell::new(&base_url, 800.0, 480.0);
    assert_eq!(shell.active().scroll_y, 0.0);

    // Tab focuses checkbox below the fold -> auto-scrolls viewport into view.
    shell.handle_key_action(KeyAction::FocusNext);
    assert!(
        shell.active().scroll_y > 200.0,
        "Tab focus must scroll below-fold control into view (got scroll_y={})",
        shell.active().scroll_y
    );

    // Space toggles the focused checkbox.
    shell.handle_key_action(KeyAction::ActivateFocused);

    // Tab moves focus to Submit button, Enter submits enclosing form with agree=yes.
    shell.handle_key_action(KeyAction::FocusNext);
    shell.handle_key_action(KeyAction::Enter);
    server.join().unwrap();

    assert!(shell.active().url.contains("/submit"));
    let has_confirmed = shell.build_frame_commands().into_iter().any(|c| match c {
        DisplayCommand::Text { text, .. } => text.contains("AGREE_CONFIRMED"),
        _ => false,
    });
    assert!(has_confirmed, "Space checkbox toggle + Tab + Enter submit must check agree=yes");
}

#[test]
fn view_source_ctrl_u_and_view_source_scheme() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind view-source server");
    let addr = listener.local_addr().unwrap();

    let server = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept");
            let _req = read_http_request_line(&mut stream);
            let body = b"<!DOCTYPE html>\n<html><head><title>SrcDemo</title></head>\n<body><p class=\"hero\">LineThree</p></body></html>";
            send_http(&mut stream, "200 OK", "Content-Type: text/html; charset=utf-8\r\n", body);
        }
    });

    let page_url = format!("http://{addr}/demo");
    let mut shell = BrowserShell::new(&page_url, 1024.0, 768.0);
    shell.handle_key_action(KeyAction::ViewSource);
    assert_eq!(shell.tabs.len(), 2);
    assert_eq!(shell.active().url, format!("view-source:{page_url}"));

    let texts: Vec<String> = shell
        .build_frame_commands()
        .into_iter()
        .filter_map(|c| match c {
            DisplayCommand::Text { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert!(texts.iter().any(|t| t.contains("1 |")));
    assert!(texts.iter().any(|t| t.contains("LineThree")));

    // Direct navigation to view-source:<url> fetches and renders source cleanly.
    shell.navigate(&normalize_url(&format!("  view-source:{page_url}  ")));
    server.join().unwrap();
    assert_eq!(shell.active().url, format!("view-source:{page_url}"));
    let direct_texts: Vec<String> = shell
        .build_frame_commands()
        .into_iter()
        .filter_map(|c| match c {
            DisplayCommand::Text { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert!(direct_texts.iter().any(|t| t.contains("SrcDemo")));

    // Nested view-source is rejected safely.
    shell.navigate("view-source:view-source:uranium://welcome");
    let err_texts: Vec<String> = shell
        .build_frame_commands()
        .into_iter()
        .filter_map(|c| match c {
            DisplayCommand::Text { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert!(err_texts.iter().any(|t| t.contains("Nested view-source")));
}

#[test]
fn download_manager_attachment_anchor_download_redirect_policy_and_ui() {
    let storage_dir = TempDirGuard::new("conv_dl_store");
    let dl_dir = TempDirGuard::new("conv_dl_files");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind download server");
    let addr = listener.local_addr().unwrap();

    let server = thread::spawn(move || {
        for _ in 0..4 {
            let (mut stream, _) = listener.accept().expect("accept");
            let req = read_http_request_line(&mut stream);
            if req.contains("GET /report") {
                send_http(
                    &mut stream,
                    "200 OK",
                    "Content-Type: text/plain\r\nContent-Disposition: attachment; filename=\"../../evil\\report?.pdf\"\r\n",
                    b"PDF-DATA-12345",
                );
            } else if req.contains("GET /asset.bin") {
                send_http(
                    &mut stream,
                    "200 OK",
                    "Content-Type: text/plain\r\n",
                    b"CUSTOM_PAYLOAD_999",
                );
            } else if req.contains("GET /bad-redir") {
                send_http(
                    &mut stream,
                    "302 Found",
                    "Location: file:///etc/passwd\r\n",
                    b"",
                );
            } else {
                let body = b"<!DOCTYPE html><html><title>Downloads Host</title><body>\
                    <p><a href=\"/asset.bin\" download=\"custom_name.dat\">Save Asset</a></p>\
                    <p><a href=\"/report\">Get Report</a></p>\
                    </body></html>";
                send_http(
                    &mut stream,
                    "200 OK",
                    "Content-Type: text/html; charset=utf-8\r\n",
                    body,
                );
            }
        }
    });

    let mut storage = BrowserStorage::open_in(storage_dir.0.clone());
    storage.set_downloads_dir(dl_dir.0.clone());
    let base_url = format!("http://{addr}");
    let mut shell = BrowserShell::with_storage(&base_url, 1024.0, 768.0, storage);

    // 1. Navigating to an attachment response downloads file without clobbering active page.
    shell.navigate(&format!("{base_url}/report"));
    assert_eq!(shell.active().url, normalize_url(&base_url));
    assert_eq!(shell.storage.downloads().len(), 1);
    assert_eq!(shell.storage.downloads()[0].filename, "report_.pdf");
    assert_eq!(shell.storage.downloads()[0].status, DownloadStatus::Completed);
    assert_eq!(
        fs::read(dl_dir.0.join("report_.pdf")).expect("read saved attachment"),
        b"PDF-DATA-12345"
    );

    // 2. Clicking `<a href="/asset.bin" download="custom_name.dat">` saves with custom override name.
    let (ax, ay) = find_rendered_text_center(&shell, "Save Asset", CHROME_TOP_HEIGHT, 768.0);
    shell.handle_click(ax, ay);
    assert_eq!(shell.storage.downloads().len(), 2);
    assert_eq!(shell.storage.downloads()[1].filename, "custom_name.dat");
    assert_eq!(
        fs::read(dl_dir.0.join("custom_name.dat")).expect("read custom asset"),
        b"CUSTOM_PAYLOAD_999"
    );

    // 3. Blocking HTTP -> file:/// redirect on download.
    shell.start_download(&format!("{base_url}/bad-redir"), None);
    server.join().unwrap();
    assert_eq!(shell.storage.downloads().len(), 3);
    assert_eq!(shell.storage.downloads()[2].status, DownloadStatus::Failed);
    assert!(shell.storage.downloads()[2].error.is_some());

    // 4. Ctrl+J opens uranium://downloads showing records + status HUD reflects downloads.
    shell.handle_key_action(KeyAction::OpenDownloads);
    assert_eq!(shell.active().url, "uranium://downloads");
    let dl_texts: Vec<String> = shell
        .build_frame_commands()
        .into_iter()
        .filter_map(|c| match c {
            DisplayCommand::Text { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert!(dl_texts.iter().any(|t| t.contains("report_.pdf")));
    assert!(dl_texts.iter().any(|t| t.contains("custom_name.dat")));

    // 5. Downloads list persists across BrowserStorage reopen.
    drop(shell);
    let reopened = BrowserStorage::open_in(storage_dir.0.clone());
    assert_eq!(reopened.downloads().len(), 3);
    assert_eq!(reopened.downloads()[0].filename, "report_.pdf");
}

#[test]
fn async_load_page_to_attachment_restores_url_and_handles_concurrent_downloads() {
    let storage_dir = TempDirGuard::new("conv_async_dl_store");
    let dl_dir = TempDirGuard::new("conv_async_dl_files");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind async download server");
    let addr = listener.local_addr().unwrap();

    let server = thread::spawn(move || {
        for _ in 0..4 {
            let (mut stream, _) = listener.accept().expect("accept");
            let req = read_http_request_line(&mut stream);
            if req.contains("GET /att1") {
                send_http(
                    &mut stream,
                    "200 OK",
                    "Content-Type: text/plain\r\nContent-Disposition: attachment; filename=\"async_a.bin\"\r\n",
                    b"AAA_ASYNC",
                );
            } else if req.contains("GET /dl2") {
                send_http(
                    &mut stream,
                    "200 OK",
                    "Content-Type: application/octet-stream\r\n",
                    b"BBB_CONCUR",
                );
            } else if req.contains("GET /dl3") {
                send_http(
                    &mut stream,
                    "200 OK",
                    "Content-Type: application/octet-stream\r\n",
                    b"CCC_CONCUR",
                );
            } else {
                send_http(
                    &mut stream,
                    "200 OK",
                    "Content-Type: text/html; charset=utf-8\r\n",
                    b"<!DOCTYPE html><html><title>AsyncHome</title><body><p>SourcePage</p></body></html>",
                );
            }
        }
    });

    let mut storage = BrowserStorage::open_in(storage_dir.0.clone());
    storage.set_downloads_dir(dl_dir.0.clone());
    let base_url = format!("http://{addr}");
    let home_url = normalize_url(&format!("{base_url}/home"));
    let mut shell = BrowserShell::with_storage(&home_url, 1024.0, 768.0, storage);
    shell.enable_async_network(None);

    // 1. Async LoadPage -> attachment response keeps source tab.url & restores address_input.
    shell.navigate_or_async(&format!("{base_url}/att1"));
    for _ in 0..200 {
        let _ = shell.poll_network();
        if !shell.active().is_loading && !shell.storage.downloads().is_empty() {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!shell.active().is_loading);
    assert_eq!(shell.active().url, home_url);
    assert_eq!(shell.address_input, home_url);
    assert_eq!(shell.storage.downloads().len(), 1);
    assert_eq!(
        fs::read(dl_dir.0.join("async_a.bin")).expect("async_a.bin saved"),
        b"AAA_ASYNC"
    );

    // 2. Concurrent async downloads get distinct monotonic IDs without overwriting each other.
    shell.start_download(&format!("{base_url}/dl2"), Some("c1.bin".to_string()));
    shell.start_download(&format!("{base_url}/dl3"), Some("c2.bin".to_string()));
    for _ in 0..200 {
        let _ = shell.poll_network();
        if shell.storage.downloads().len() >= 3 {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
    server.join().unwrap();

    assert_eq!(shell.storage.downloads().len(), 3);
    assert_ne!(shell.storage.downloads()[1].id, shell.storage.downloads()[2].id);
    assert!(dl_dir.0.join("c1.bin").exists());
    assert!(dl_dir.0.join("c2.bin").exists());
}
