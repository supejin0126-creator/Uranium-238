use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread;
use std::time::{Duration, Instant};

use uranium_238::engine::DisplayCommand;
use uranium_238::font::FontAtlas;
use uranium_238::shell::{
    BrowserShell, ContextMenuAction, KeyAction, ShellAction, CHROME_TOP_HEIGHT, TAB_BAR_HEIGHT,
};
use uranium_238::storage::{BrowserStorage, SessionTabEntry};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("uranium_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp session dir");
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn tab_reopen_duplicate_switching_and_jump_shortcuts() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    shell.new_tab("uranium://bench");
    assert!(shell.handle_scroll(-320.0) == ShellAction::Redraw);
    let saved_scroll = shell.active().scroll_y;
    assert!(saved_scroll > 50.0);

    shell.new_tab("uranium://arch");
    assert_eq!(shell.tabs.len(), 3);
    assert_eq!(shell.active_tab, 2);

    // Close tab 1 (bench with scroll_y) and reopen it via Ctrl+Shift+T
    shell.close_tab(1);
    assert_eq!(shell.tabs.len(), 2);
    assert_eq!(shell.reopen_closed_tab(), ShellAction::Redraw);
    assert_eq!(shell.tabs.len(), 3);
    assert_eq!(shell.active().url, "uranium://bench");
    assert!((shell.active().scroll_y - saved_scroll).abs() < 2.0);
    assert!(shell.toast_banner.is_some());

    // Ctrl+1..9 jump and Ctrl+9 -> last tab
    assert_eq!(shell.handle_key_action(KeyAction::JumpToTab(0)), ShellAction::Redraw);
    assert_eq!(shell.active_tab, 0);
    assert_eq!(shell.active().url, "uranium://welcome");

    assert_eq!(shell.handle_key_action(KeyAction::JumpToTab(8)), ShellAction::Redraw);
    assert_eq!(shell.active_tab, 2);
    assert_eq!(shell.active().url, "uranium://bench");

    // PrevTab wraps / steps backward cleanly
    assert_eq!(shell.handle_key_action(KeyAction::PrevTab), ShellAction::Redraw);
    assert_eq!(shell.active_tab, 1);
    assert_eq!(shell.active().url, "uranium://arch");

    // DuplicateTab (Ctrl+Shift+D) clones URL and zoom
    shell.zoom_in();
    let zoomed = shell.active().zoom;
    assert_eq!(shell.handle_key_action(KeyAction::DuplicateTab), ShellAction::Redraw);
    assert_eq!(shell.tabs.len(), 4);
    assert_eq!(shell.active().url, "uranium://arch");
    assert!((shell.active().zoom - zoomed).abs() < 0.01);

    // Closed tab stack works via ReopenClosedTab KeyAction when closing last extra tab
    shell.handle_key_action(KeyAction::CloseTab);
    assert_eq!(shell.tabs.len(), 3);
    assert_eq!(shell.handle_key_action(KeyAction::ReopenClosedTab), ShellAction::Redraw);
    assert_eq!(shell.tabs.len(), 4);
}

#[test]
fn omnibox_autocomplete_keyboard_navigation_click_and_escape() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    shell.navigate("uranium://bench");
    shell.handle_key_action(KeyAction::ToggleBookmark);
    shell.navigate("uranium://welcome");

    shell.handle_key_action(KeyAction::FocusAddress);
    shell.handle_text_input("ben");
    assert!(shell.autocomplete.visible);
    assert!(!shell.autocomplete.items.is_empty());
    assert!(shell.autocomplete.items.len() <= 6);
    assert_eq!(shell.autocomplete.items[0].url, "uranium://bench");

    // Up/Down updates address bar preview
    assert_eq!(shell.handle_key_action(KeyAction::Down), ShellAction::Redraw);
    assert_eq!(shell.autocomplete.selected_idx, Some(0));
    assert_eq!(shell.address_input, "uranium://bench");

    // Frame commands include dropdown border/text when visible
    let cmds = shell.build_frame_commands();
    assert!(cmds.iter().any(|c| matches!(c, DisplayCommand::Text { text, .. } if text.contains("uranium://bench"))));

    // Clicking a dropdown row navigates immediately
    let rect = shell.autocomplete_dropdown_rect().expect("dropdown rect must exist");
    shell.handle_click(rect.x + 40.0, rect.y + 14.0);
    assert!(!shell.autocomplete.visible);
    assert!(!shell.address_focused);
    assert_eq!(shell.active().url, "uranium://bench");

    // Escape closes dropdown & blurs address bar
    shell.handle_key_action(KeyAction::FocusAddress);
    shell.handle_text_input("lab");
    assert!(shell.autocomplete.visible);
    assert_eq!(shell.handle_key_action(KeyAction::Escape), ShellAction::Redraw);
    assert!(!shell.autocomplete.visible);
    assert!(!shell.address_focused);
}

#[test]
fn session_persistence_saves_and_restores_tabs_scroll_and_active_index() {
    let guard = TempDirGuard::new("session_restore");
    {
        let store = BrowserStorage::open_in(guard.0.clone());
        let mut shell = BrowserShell::with_storage("uranium://welcome", 1280.0, 800.0, store);
        shell.new_tab("uranium://bench");
        shell.handle_scroll(-280.0);
        assert!(shell.active().scroll_y > 40.0);
        shell.new_tab("uranium://arch");
        shell.switch_tab(1);
        shell.save_session_to_storage();
    }

    let reloaded_store = BrowserStorage::open_in(guard.0.clone());
    let snap = reloaded_store.load_session().expect("session.tsv should reload");
    assert_eq!(snap.tabs.len(), 3);
    assert_eq!(snap.active_tab, 1);

    let mut restored = BrowserShell::with_session_restore(1280.0, 800.0, reloaded_store);
    assert_eq!(restored.tabs.len(), 3);
    assert_eq!(restored.active_tab, 1);
    assert_eq!(restored.active().url, "uranium://bench");
    assert!(restored.active().scroll_y > 40.0);
    assert_eq!(restored.tabs[0].url, "uranium://welcome");
    assert_eq!(restored.tabs[2].url, "uranium://arch");

    restored.storage.clear_session();
    assert!(restored.storage.load_session().is_none());
}

#[test]
fn reader_mode_context_menu_home_and_shortcut_helpers() {
    let mut shell = BrowserShell::new("uranium://arch", 1280.0, 800.0);

    // Reader mode toggle (Alt+R) + revert + HUD toast
    assert!(!shell.active().reader_mode);
    assert_eq!(shell.handle_key_action(KeyAction::ToggleReaderMode), ShellAction::Redraw);
    assert!(shell.active().reader_mode);
    assert!(shell
        .toast_banner
        .as_ref()
        .is_some_and(|(m, _)| m.contains("Reader Mode ON")));

    assert_eq!(shell.handle_key_action(KeyAction::ToggleReaderMode), ShellAction::Redraw);
    assert!(!shell.active().reader_mode);

    // Right-click menu exposes new convenience actions & triggers CopyPageUrl / ScrollToTop
    shell.navigate("uranium://bench");
    shell.handle_scroll(-260.0);
    assert!(shell.active().scroll_y > 20.0);
    shell.handle_right_click(400.0, CHROME_TOP_HEIGHT + 120.0);
    let menu = shell.context_menu.clone().expect("context menu open");
    assert!(menu.items.iter().any(|i| i.action == ContextMenuAction::DuplicateTab));
    assert!(menu.items.iter().any(|i| i.action == ContextMenuAction::CopyPageUrl));
    assert!(menu.items.iter().any(|i| i.action == ContextMenuAction::ToggleReaderMode));
    assert!(menu.items.iter().any(|i| i.action == ContextMenuAction::ScrollToTop && i.enabled));

    let copy_idx = menu
        .items
        .iter()
        .position(|i| i.action == ContextMenuAction::CopyPageUrl)
        .unwrap();
    shell.handle_click(menu.x + 30.0, menu.y + 6.0 + copy_idx as f32 * 26.0 + 10.0);
    assert_eq!(shell.take_pending_clipboard_text().as_deref(), Some("uranium://bench"));

    shell.handle_right_click(400.0, CHROME_TOP_HEIGHT + 120.0);
    let menu2 = shell.context_menu.clone().expect("context menu open again");
    let top_idx = menu2
        .items
        .iter()
        .position(|i| i.action == ContextMenuAction::ScrollToTop)
        .unwrap();
    shell.handle_click(menu2.x + 30.0, menu2.y + 6.0 + top_idx as f32 * 26.0 + 10.0);
    assert!(shell.active().scroll_y <= 0.1);

    // FindNext / FindPrev (F3 / Shift+F3)
    shell.handle_key_action(KeyAction::FindInPage);
    shell.handle_text_input("ITEM");
    assert!(shell.find_matches.len() > 1);
    shell.handle_key_action(KeyAction::FindNext);
    assert_eq!(shell.find_active_idx, 1);
    shell.handle_key_action(KeyAction::FindPrev);
    assert_eq!(shell.find_active_idx, 0);

    // Ctrl+H -> History, Ctrl+Shift+O -> Bookmarks, Alt+Home & Nav H button -> Welcome
    shell.handle_key_action(KeyAction::OpenHistory);
    assert_eq!(shell.active().url, "uranium://history");
    shell.handle_key_action(KeyAction::OpenBookmarks);
    assert_eq!(shell.active().url, "uranium://bookmarks");
    shell.handle_key_action(KeyAction::GoHome);
    assert_eq!(shell.active().url, "uranium://welcome");

    shell.navigate("uranium://arch");
    // Home ("H") button sits at x=118..150 on Nav Bar
    shell.handle_click(132.0, TAB_BAR_HEIGHT + 16.0);
    assert_eq!(shell.active().url, "uranium://welcome");
}

#[test]
fn async_gui_session_restore_loads_nonblocking_with_text_measurer_and_scroll() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock session server");
    listener.set_nonblocking(true).expect("set nonblocking");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);

    let srv = thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut s, _)) => {
                    let mut buf = [0u8; 2048];
                    let n = s.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/");
                    let title = if path == "/two" { "Tab Two" } else { "Tab One" };
                    let html = format!(
                        "<html><head><title>{title}</title></head><body style=\"height:2200px;\"><h1>{title}</h1></body></html>"
                    );
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        html.len(),
                        html
                    );
                    let _ = s.write_all(resp.as_bytes());
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(8));
                }
                Err(_) => break,
            }
        }
    });

    let guard = TempDirGuard::new("async_session");
    let url_one = format!("http://{addr}/one");
    let url_two = format!("http://{addr}/two");
    {
        let mut store = BrowserStorage::open_in(guard.0.clone());
        store.save_session(
            1,
            &[
                SessionTabEntry { url: url_one.clone(), scroll_y: 180.0 },
                SessionTabEntry { url: url_two.clone(), scroll_y: 260.0 },
            ],
        );
    }

    let store = BrowserStorage::open_in(guard.0.clone());
    let mut shell = BrowserShell::with_storage_deferred(1280.0, 800.0, store);
    let atlas = FontAtlas::new();
    shell.set_text_measurer(Some(atlas.text_measurer()));
    shell.enable_async_network(None);
    shell.start_gui_session(None);

    // Must initiate async loading without blocking before network finishes.
    assert_eq!(shell.tabs.len(), 2);
    assert_eq!(shell.active_tab, 1);
    assert!(shell.tabs[0].is_loading);
    assert!(shell.tabs[1].is_loading);

    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        shell.poll_network();
        if !shell.tabs[0].is_loading && !shell.tabs[1].is_loading {
            break;
        }
        thread::sleep(Duration::from_millis(12));
    }

    assert!(!shell.tabs[0].is_loading);
    assert!(!shell.tabs[1].is_loading);
    assert_eq!(shell.tabs[0].title, "Tab One");
    assert_eq!(shell.tabs[1].title, "Tab Two");
    assert!((shell.tabs[0].scroll_y - 180.0).abs() < 2.0);
    assert!((shell.tabs[1].scroll_y - 260.0).abs() < 2.0);

    stop.store(true, Ordering::Relaxed);
    let _ = srv.join();
}
