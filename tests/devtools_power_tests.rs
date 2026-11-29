use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use uranium_238::engine::DisplayCommand;
use uranium_238::net;
use uranium_238::shell::{BrowserShell, DevToolsTab, KeyAction, CHROME_TOP_HEIGHT};
use uranium_238::storage::BrowserStorage;

#[test]
fn bench_100k_generates_diverse_100k_dom_and_bounded_inspect_tree() {
    let mut shell = BrowserShell::new("uranium://bench-100k", 1280.0, 800.0);
    let count = shell.active().doc.dom_node_count();
    assert!(
        (95_000..=105_000).contains(&count),
        "expected uranium://bench-100k DOM count in 95,000..=105,000, got {count}"
    );
    assert!(shell.active().doc.content_height() > 10_000.0);

    // DevTools DOM tree inspection must remain bounded on 100k-node pages so F12 stays responsive.
    let inspect_tree = shell.active().doc.inspect_dom_tree();
    assert!(!inspect_tree.is_empty());
    assert!(
        inspect_tree.len() <= 500,
        "inspect_dom_tree must stay bounded (got {})",
        inspect_tree.len()
    );

    shell.handle_key_action(KeyAction::ToggleDevTools);
    assert!(shell.devtools.open);
    let cmds = shell.build_frame_commands();
    assert!(!cmds.is_empty());
}

#[test]
fn http_cookie_jar_persists_across_local_requests_and_devtools_clear() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback test server");
    let addr = listener.local_addr().unwrap();

    let server_handle = thread::spawn(move || {
        for req_idx in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept client");
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req_str = String::from_utf8_lossy(&buf[..n]);
            if req_idx == 0 {
                let body = "<!DOCTYPE html><html><title>Login</title><body><p>Cookie Issued</p></body></html>";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nSet-Cookie: uranium_sess=hello123; Path=/; Max-Age=3600\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            } else {
                let has_cookie = req_str
                    .lines()
                    .any(|l| l.to_ascii_lowercase().starts_with("cookie:") && l.contains("uranium_sess=hello123"));
                let body = if has_cookie {
                    "<!DOCTYPE html><html><title>Authed</title><body><p>COOKIE_VERIFIED</p></body></html>"
                } else {
                    "<!DOCTYPE html><html><title>Anon</title><body><p>NO_COOKIE</p></body></html>"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        }
    });

    let mut dir = std::env::temp_dir();
    dir.push(format!("uranium_integ_cookie_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);

    let storage = BrowserStorage::open_in(dir.clone());
    let base_url = format!("http://{addr}");
    let mut shell = BrowserShell::with_storage(&format!("{base_url}/login"), 1024.0, 768.0, storage);
    assert_eq!(shell.storage.cookie_snapshot().len(), 1);
    assert_eq!(shell.storage.cookie_snapshot()[0].name, "uranium_sess");

    shell.navigate(&format!("{base_url}/profile"));
    let has_verified = shell.build_frame_commands().iter().any(|c| match c {
        DisplayCommand::Text { text, .. } => text.contains("COOKIE_VERIFIED"),
        _ => false,
    });
    assert!(has_verified, "second HTTP request must carry stored Cookie header");

    // Verify DevTools Network tab logged both requests and Storage Clear Cookies works.
    assert!(shell.network_log.len() >= 2);
    shell.handle_key_action(KeyAction::ToggleDevTools);
    let panel = shell.devtools_panel_rect().expect("devtools open");
    shell.handle_click(panel.x + 180.0, panel.y + 10.0);
    assert_eq!(shell.devtools.active_tab, DevToolsTab::Storage);
    // Click Clear Cookies button
    shell.handle_click(panel.x + 30.0, panel.y + 46.0);
    assert!(shell.storage.cookie_snapshot().is_empty());

    let _ = server_handle.join();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn right_click_link_opens_new_tab_respecting_scheme_policy() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    // Find first link rect on uranium://welcome by scanning screen coordinates inside page viewport
    let mut link_pos = None;
    for y in (CHROME_TOP_HEIGHT as i32 + 40..600).step_by(12) {
        for x in (40..900).step_by(30) {
            if let Some(hit) = shell.hit_test_at_screen(x as f32, y as f32) {
                if hit.href.is_some() {
                    link_pos = Some((x as f32, y as f32));
                    break;
                }
            }
        }
        if link_pos.is_some() {
            break;
        }
    }
    let (lx, ly) = link_pos.expect("uranium://welcome must have clickable link");
    shell.handle_right_click(lx, ly);
    let menu = shell.context_menu.clone().expect("context menu shown");
    let open_item_idx = menu
        .items
        .iter()
        .position(|i| matches!(i.action, uranium_238::shell::ContextMenuAction::OpenLinkInNewTab(_)))
        .expect("Open Link in New Tab item present");
    let mr = menu.rect();
    shell.handle_click(mr.x + 24.0, mr.y + 6.0 + open_item_idx as f32 * 26.0 + 12.0);
    assert_eq!(shell.tabs.len(), 2);
    assert!(net::is_link_navigation_allowed("uranium://welcome", &shell.active().url));
}
