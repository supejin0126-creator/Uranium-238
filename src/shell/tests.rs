use crate::engine::{DisplayCommand, FormSubmission, PageDocument};
use crate::net::{DecodedImage, NetEvent};

use super::{
    BrowserShell, KeyAction, ShellAction, BOOKMARK_BAR_HEIGHT, CHROME_TOP_HEIGHT,
};

#[test]
fn address_bar_utf8_editing_and_escape() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    shell.handle_key_action(KeyAction::FocusAddress);
    shell.handle_text_input("안녕ab");
    assert_eq!(shell.address_input, "안녕ab");
    assert_eq!(shell.cursor_byte_idx, "안녕ab".len());

    shell.handle_key_action(KeyAction::Left);
    shell.handle_key_action(KeyAction::Left);
    shell.handle_key_action(KeyAction::Backspace);
    assert_eq!(shell.address_input, "안ab");

    shell.handle_key_action(KeyAction::Delete);
    assert_eq!(shell.address_input, "안b");

    shell.handle_key_action(KeyAction::Home);
    assert_eq!(shell.cursor_byte_idx, 0);
    shell.handle_key_action(KeyAction::End);
    assert_eq!(shell.cursor_byte_idx, shell.address_input.len());

    shell.handle_key_action(KeyAction::Escape);
    assert!(!shell.address_focused);
    assert_eq!(shell.address_input, "uranium://welcome");
}

#[test]
fn mouse_move_updates_hover_href_and_blocks_http_to_file_click() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    let link_rect = shell
        .active()
        .doc
        .display_list()
        .iter()
        .find_map(|cmd| match cmd {
            DisplayCommand::Text { rect, text, .. } if text.contains("Benchmark") => Some(*rect),
            _ => None,
        })
        .expect("Benchmark link must exist");

    let sx = link_rect.x + 10.0;
    let sy = CHROME_TOP_HEIGHT + link_rect.y + 6.0;
    assert_eq!(shell.handle_mouse_move(sx, sy), ShellAction::Redraw);
    assert_eq!(shell.hover_href.as_deref(), Some("uranium://bench"));

    assert_eq!(shell.handle_mouse_move(5.0, 5.0), ShellAction::Redraw);
    assert!(shell.hover_href.is_none());

    let evil_html =
        r#"<html><body><a href="file:///C:/Windows/win.ini">Read Local</a></body></html>"#;
    shell.active_mut().url = "https://untrusted.example/".to_string();
    shell.active_mut().doc = PageDocument::render_page(evil_html, "", 1280.0, 700.0);
    let evil_rect = shell
        .active()
        .doc
        .display_list()
        .iter()
        .find_map(|cmd| match cmd {
            DisplayCommand::Text { rect, text, .. } if text.contains("Read Local") => Some(*rect),
            _ => None,
        })
        .expect("evil link text must exist");

    shell.handle_click(
        evil_rect.x + 10.0,
        CHROME_TOP_HEIGHT + evil_rect.y + 5.0,
    );
    assert_eq!(shell.active().url, "https://untrusted.example/");
}

#[test]
fn bookmarks_history_find_and_selection_work_in_shell() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    shell.handle_key_action(KeyAction::ToggleBookmark);
    assert!(shell.storage.is_bookmarked("uranium://welcome"));

    shell.navigate("uranium://bookmarks");
    assert!(shell.active().title.contains("Bookmarks"));
    shell.navigate("uranium://history");
    assert!(shell.active().title.contains("History"));

    shell.navigate("uranium://welcome");
    shell.handle_key_action(KeyAction::FindInPage);
    assert!(shell.find_bar_open);
    shell.handle_text_input("Arena");
    assert!(!shell.find_matches.is_empty());
    shell.handle_key_action(KeyAction::Escape);
    assert!(!shell.find_bar_open);
}

#[test]
fn post_form_never_leaks_params_into_url_or_history() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    shell.submit_form(FormSubmission {
        action: "uranium://search".to_string(),
        method: "POST".to_string(),
        params: vec![("password".to_string(), "TopSecret123".to_string())],
    });
    assert!(!shell.active().url.contains("TopSecret123"));
    assert!(!shell.address_input.contains("TopSecret123"));
    assert!(shell
        .storage
        .history()
        .iter()
        .all(|h| !h.url.contains("TopSecret123") && !h.url.contains("password")));
    assert_eq!(shell.active().status_code, 405);

    // Multi-byte UTF-8 non-HTTP target where byte 8 lands mid-codepoint must not panic
    shell.submit_form(FormSubmission {
        action: "file://한글".to_string(),
        method: "POST".to_string(),
        params: vec![("token".to_string(), "SecretToken".to_string())],
    });
    assert_eq!(shell.active().url, "file://한글");
    assert!(!shell.active().url.contains("SecretToken"));
    assert_eq!(shell.active().status_code, 405);
}

#[test]
fn stale_generation_image_event_does_not_poison_caches() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    shell.take_pending_gpu_images();
    let tab_id = shell.active().id;
    let stale_gen = shell.active().load_generation;

    // Simulate navigating away so generation advances and active URL changes.
    shell.navigate("https://site-b.example/page.html");
    assert_ne!(shell.active().load_generation, stale_gen);

    let changed = shell.apply_network_events(vec![
        NetEvent::ImageLoaded {
            tab_id,
            generation: stale_gen,
            src: "logo.png".to_string(),
            resolved_url: "https://site-a.example/logo.png".to_string(),
            result: Ok(DecodedImage {
                width: 32,
                height: 32,
                rgba: vec![255; 32 * 32 * 4],
            }),
        },
        NetEvent::ImageLoaded {
            tab_id,
            generation: stale_gen,
            src: "broken.png".to_string(),
            resolved_url: "https://site-b.example/broken.png".to_string(),
            result: Err("404".to_string()),
        },
    ]);

    assert!(!changed);
    assert!(!shell.image_dims.contains_key("https://site-a.example/logo.png"));
    assert!(!shell.failed_images.contains("https://site-b.example/broken.png"));
    assert!(shell.take_pending_gpu_images().is_empty());
}

#[test]
fn dragging_selection_resets_when_cleared_on_navigate() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    shell.handle_mouse_down(100.0, CHROME_TOP_HEIGHT + 40.0);
    assert!(shell.dragging_selection);
    shell.navigate("uranium://arch");
    assert!(!shell.dragging_selection);
}

#[test]
fn gpu_eviction_clears_uploaded_key_and_requeues_active_image() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    let initial_uploads = shell.take_pending_gpu_images();
    assert_eq!(initial_uploads.len(), 1);
    assert_eq!(initial_uploads[0].0, "uranium://logo.png");
    assert!(shell.gpu_uploaded_keys.contains("uranium://logo.png"));

    shell.enable_async_network(None);
    shell.mark_gpu_evicted(&["uranium://logo.png".to_string()]);
    assert!(!shell.gpu_uploaded_keys.contains("uranium://logo.png"));

    let mut reuploaded = false;
    for _ in 0..100 {
        if shell.poll_network() {
            let pending = shell.take_pending_gpu_images();
            if pending.iter().any(|(k, _)| k == "uranium://logo.png") {
                reuploaded = true;
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(reuploaded, "evicted visible image should re-queue and re-upload");
}

#[test]
fn close_tab_requeues_evicted_images_for_remaining_tab() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    let initial = shell.take_pending_gpu_images();
    assert_eq!(initial.len(), 1);
    assert_eq!(initial[0].0, "uranium://logo.png");
    assert!(shell.gpu_uploaded_keys.contains("uranium://logo.png"));

    shell.enable_async_network(None);
    shell.new_tab("uranium://bench");
    for _ in 0..100 {
        if shell.poll_network() && !shell.active().is_loading {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(shell.active().url, "uranium://bench");

    // Evict logo while active tab is uranium://bench (which has no images),
    // then close the bench tab so uranium://welcome becomes active again.
    shell.mark_gpu_evicted(&["uranium://logo.png".to_string()]);
    assert!(!shell.gpu_uploaded_keys.contains("uranium://logo.png"));

    shell.close_tab(1);
    assert_eq!(shell.tabs.len(), 1);
    assert_eq!(shell.active().url, "uranium://welcome");

    let mut reuploaded = false;
    for _ in 0..100 {
        if shell.poll_network() {
            let pending = shell.take_pending_gpu_images();
            if pending.iter().any(|(k, _)| k == "uranium://logo.png") {
                reuploaded = true;
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        reuploaded,
        "closing active tab must re-queue GPU-evicted images for the surviving active tab"
    );
}

#[test]
fn inner_scroll_absorbs_wheel_before_outer_page_and_chains_at_limit() {
    let html = r#"<!DOCTYPE html>
<html><body style="margin: 0; padding: 16px;">
  <div style="width: 300px; height: 80px; overflow: auto; border: 1px solid #334155;">
    <p>Inner Line 01</p><p>Inner Line 02</p><p>Inner Line 03</p>
    <p>Inner Line 04</p><p>Inner Line 05</p><p>Inner Line 06</p>
    <p>Inner Line 07</p><p>Inner Line 08</p><p>Inner Line 09</p>
  </div>
  <div style="height: 1400px;">Outer Spacer</div>
</body></html>"#;

    let mut shell = BrowserShell::new("uranium://welcome", 1024.0, 768.0);
    shell.active_mut().doc = PageDocument::render_page(html, "", 1024.0, 666.0);

    let find_line1_y = |sh: &BrowserShell| {
        sh.active()
            .doc
            .display_list()
            .iter()
            .find_map(|c| match c {
                DisplayCommand::Text { rect, text, .. } if text.contains("Inner Line 01") => {
                    Some(rect.y)
                }
                _ => None,
            })
            .expect("Inner Line 01 must exist")
    };
    let y_before = find_line1_y(&shell);

    // Move mouse over the inner scroll box, then send negative winit wheel delta (scroll down)
    shell.handle_mouse_move(60.0, CHROME_TOP_HEIGHT + 40.0);
    assert_eq!(shell.handle_scroll(-50.0), ShellAction::Redraw);
    assert_eq!(
        shell.active().scroll_y,
        0.0,
        "outer page must stay at scroll_y=0 while inner box can scroll"
    );
    let y_after = find_line1_y(&shell);
    assert!(
        y_after < y_before - 10.0,
        "inner scrollable content must shift up: before={y_before}, after={y_after}"
    );

    // Exhaust inner scroll, then verify subsequent scroll down chains to outer page
    for _ in 0..20 {
        shell.handle_scroll(-120.0);
    }
    assert!(
        shell.active().scroll_y > 0.0,
        "scroll must chain to outer document once inner container hits bottom"
    );
}

#[test]
fn zoom_scales_display_commands_and_relayouts_viewport() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    let base_max_font = shell
        .build_frame_commands()
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::Text { font_size, .. } => Some(*font_size),
            _ => None,
        })
        .fold(0.0f32, f32::max);

    assert_eq!(shell.handle_key_action(KeyAction::ZoomIn), ShellAction::Redraw);
    assert!((shell.active().zoom - 1.1).abs() < 0.001);
    let zoomed_max_font = shell
        .build_frame_commands()
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::Text { font_size, .. } => Some(*font_size),
            _ => None,
        })
        .fold(0.0f32, f32::max);
    assert!(zoomed_max_font > base_max_font);

    assert_eq!(
        shell.handle_key_action(KeyAction::ZoomReset),
        ShellAction::Redraw
    );
    assert!((shell.active().zoom - 1.0).abs() < 0.001);
}

#[test]
fn devtools_f12_toggle_tabs_and_highlight_overlay() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    assert!(!shell.devtools.open);
    shell.handle_key_action(KeyAction::ToggleDevTools);
    assert!(shell.devtools.open);
    let panel = shell.devtools_panel_rect().expect("panel rect when open");
    assert!(shell.page_viewport_rect().width < 1280.0);

    let cmds = shell.build_frame_commands();
    let texts: Vec<&str> = cmds
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(texts.iter().any(|t| t.contains("DOM Tree")));
    assert!(texts.iter().any(|t| t.contains("Computed Styles")));

    // Switch to Network & Storage tabs by clicking header tabs
    shell.handle_click(panel.x + 100.0, panel.y + 10.0);
    assert_eq!(shell.devtools.active_tab, super::DevToolsTab::Network);
    shell.handle_click(panel.x + 180.0, panel.y + 10.0);
    assert_eq!(shell.devtools.active_tab, super::DevToolsTab::Storage);
}

#[test]
fn context_menu_inspect_copy_and_escape() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    let action = shell.handle_right_click(260.0, CHROME_TOP_HEIGHT + 160.0);
    assert_eq!(action, ShellAction::Redraw);
    let menu = shell.context_menu.clone().expect("context menu open");
    assert!(menu
        .items
        .iter()
        .any(|i| matches!(i.action, super::ContextMenuAction::InspectElement(_))));

    // Click the last item ("Inspect Element")
    let mr = menu.rect();
    let inspect_y = mr.y + mr.height - 14.0;
    shell.handle_click(mr.x + 20.0, inspect_y);
    assert!(shell.context_menu.is_none());
    assert!(shell.devtools.open);

    // Re-open and dismiss with Escape
    shell.handle_right_click(200.0, CHROME_TOP_HEIGHT + 120.0);
    assert!(shell.context_menu.is_some());
    assert_eq!(shell.handle_key_action(KeyAction::Escape), ShellAction::Redraw);
    assert!(shell.context_menu.is_none());
}

#[test]
fn bookmarks_bar_view_source_focus_and_session_storage_unit() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    assert!(!shell.show_bookmarks_bar);
    assert_eq!(shell.page_viewport_rect().y, CHROME_TOP_HEIGHT);

    // Ctrl+Shift+B toggles bookmarks bar cleanly and shifts viewport down.
    assert_eq!(
        shell.handle_key_action(KeyAction::ToggleBookmarksBar),
        ShellAction::Redraw
    );
    assert!(shell.show_bookmarks_bar);
    assert_eq!(
        shell.page_viewport_rect().y,
        CHROME_TOP_HEIGHT + BOOKMARK_BAR_HEIGHT
    );

    // Click bookmark bar pill ("CSS Lab") to navigate.
    let bar_items = shell.compute_bookmarks_bar_items();
    let lab_item = bar_items
        .iter()
        .find(|i| i.url == "uranium://lab")
        .expect("default bookmarks bar includes uranium://lab");
    shell.handle_click(lab_item.rect.x + 8.0, lab_item.rect.y + 6.0);
    assert_eq!(shell.active().url, "uranium://lab");

    // Ctrl+U opens line-numbered view-source tab.
    shell.handle_key_action(KeyAction::ViewSource);
    assert_eq!(shell.tabs.len(), 2);
    assert_eq!(shell.active().url, "view-source:uranium://lab");
    let vs_texts: Vec<String> = shell
        .build_frame_commands()
        .into_iter()
        .filter_map(|c| match c {
            DisplayCommand::Text { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert!(vs_texts.iter().any(|t| t.contains("Page Source:")));

    // Per-tab session storage isolation + close cleanup.
    shell.set_session_storage("uranium://lab", "token", "tab2_secret");
    assert_eq!(
        shell.get_session_storage("uranium://lab", "token"),
        Some("tab2_secret")
    );
    shell.switch_tab(0);
    assert_eq!(shell.get_session_storage("uranium://lab", "token"), None);
    shell.close_tab(1);
    assert_eq!(shell.tabs.len(), 1);

    // Tab focus traversal across interactive links on uranium://welcome.
    shell.navigate("uranium://welcome");
    assert_eq!(
        shell.handle_key_action(KeyAction::FocusNext),
        ShellAction::Redraw
    );
    let first_focus = shell
        .active()
        .doc
        .focused_node_info()
        .expect("Tab focuses interactive element");
    assert_eq!(
        shell.handle_key_action(KeyAction::FocusNext),
        ShellAction::Redraw
    );
    let second_focus = shell
        .active()
        .doc
        .focused_node_info()
        .expect("second Tab moves focus");
    assert_ne!(first_focus.node_id, second_focus.node_id);
    shell.handle_key_action(KeyAction::FocusPrev);
    assert_eq!(
        shell.active().doc.focused_node_info().map(|h| h.node_id),
        Some(first_focus.node_id)
    );
}

#[test]
fn fixed_focus_does_not_yank_scroll_and_stale_download_event_preserves_state() {
    let mut shell = BrowserShell::new("uranium://welcome", 1024.0, 768.0);
    let (cw, ch) = shell.layout_dimensions_for(1.0);
    shell.tabs[0].doc = PageDocument::render_page(
        r##"<!DOCTYPE html><html><body>
        <div style="position: fixed; top: 0; left: 0;"><a href="#top">FixedHome</a></div>
        <div style="height: 2400px;">Long content</div>
        </body></html>"##,
        "",
        cw,
        ch,
    );
    shell.last_mouse_pos = (300.0, CHROME_TOP_HEIGHT + 200.0);
    shell.handle_scroll(-420.0);
    let scrolled = shell.active().scroll_y;
    assert!(scrolled > 350.0);

    // Focusing an element inside a position: fixed bar must not yank scroll_y to 0.
    shell.handle_key_action(KeyAction::FocusNext);
    let hit = shell
        .active()
        .doc
        .focused_node_info()
        .expect("fixed link receives Tab focus");
    assert_eq!(hit.href.as_deref(), Some("#top"));
    assert!(shell.active().doc.is_node_fixed(hit.node_id));
    assert!((shell.active().scroll_y - scrolled).abs() < 0.01);

    // Stale-generation LoadPage -> DownloadCompleted must not clear newer is_loading or url.
    shell.tabs[0].load_generation = 5;
    shell.tabs[0].is_loading = true;
    shell.tabs[0].url = "https://newer.example/page".to_string();
    shell.tabs[0].pending_restore_url = Some((5, "https://stable.example/home".to_string()));
    shell.address_input = "https://newer.example/page".to_string();

    let stale_entry = crate::storage::DownloadEntry {
        id: shell.storage.next_download_id(),
        url: "https://old.example/file.zip".to_string(),
        filename: "file.zip".to_string(),
        saved_path: String::new(),
        bytes: 12,
        mime: "application/zip".to_string(),
        status: crate::storage::DownloadStatus::Completed,
        epoch_s: 0,
        error: None,
    };
    shell.apply_network_events(vec![NetEvent::DownloadCompleted {
        tab_id: shell.tabs[0].id,
        generation: Some(4),
        entry: stale_entry,
    }]);
    assert!(shell.active().is_loading);
    assert_eq!(shell.active().url, "https://newer.example/page");
    assert_eq!(shell.storage.downloads().len(), 1);
}
