use crate::engine::{DisplayCommand, FormSubmission, PageDocument};
use crate::net::{DecodedImage, NetEvent};

use super::{BrowserShell, KeyAction, ShellAction, CHROME_TOP_HEIGHT};

#[test]
fn address_bar_utf8_editing_and_escape() {
    let mut shell = BrowserShell::new("twfwb://welcome", 1280.0, 800.0);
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
    assert_eq!(shell.address_input, "twfwb://welcome");
}

#[test]
fn mouse_move_updates_hover_href_and_blocks_http_to_file_click() {
    let mut shell = BrowserShell::new("twfwb://welcome", 1280.0, 800.0);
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
    assert_eq!(shell.hover_href.as_deref(), Some("twfwb://bench"));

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
    let mut shell = BrowserShell::new("twfwb://welcome", 1280.0, 800.0);
    shell.handle_key_action(KeyAction::ToggleBookmark);
    assert!(shell.storage.is_bookmarked("twfwb://welcome"));

    shell.navigate("twfwb://bookmarks");
    assert!(shell.active().title.contains("Bookmarks"));
    shell.navigate("twfwb://history");
    assert!(shell.active().title.contains("History"));

    shell.navigate("twfwb://welcome");
    shell.handle_key_action(KeyAction::FindInPage);
    assert!(shell.find_bar_open);
    shell.handle_text_input("Arena");
    assert!(!shell.find_matches.is_empty());
    shell.handle_key_action(KeyAction::Escape);
    assert!(!shell.find_bar_open);
}

#[test]
fn post_form_never_leaks_params_into_url_or_history() {
    let mut shell = BrowserShell::new("twfwb://welcome", 1280.0, 800.0);
    shell.submit_form(FormSubmission {
        action: "twfwb://search".to_string(),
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
    let mut shell = BrowserShell::new("twfwb://welcome", 1280.0, 800.0);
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
    let mut shell = BrowserShell::new("twfwb://welcome", 1280.0, 800.0);
    shell.handle_mouse_down(100.0, CHROME_TOP_HEIGHT + 40.0);
    assert!(shell.dragging_selection);
    shell.navigate("twfwb://arch");
    assert!(!shell.dragging_selection);
}

#[test]
fn gpu_eviction_clears_uploaded_key_and_requeues_active_image() {
    let mut shell = BrowserShell::new("twfwb://welcome", 1280.0, 800.0);
    let initial_uploads = shell.take_pending_gpu_images();
    assert_eq!(initial_uploads.len(), 1);
    assert_eq!(initial_uploads[0].0, "twfwb://logo.png");
    assert!(shell.gpu_uploaded_keys.contains("twfwb://logo.png"));

    shell.enable_async_network(None);
    shell.mark_gpu_evicted(&["twfwb://logo.png".to_string()]);
    assert!(!shell.gpu_uploaded_keys.contains("twfwb://logo.png"));

    let mut reuploaded = false;
    for _ in 0..100 {
        if shell.poll_network() {
            let pending = shell.take_pending_gpu_images();
            if pending.iter().any(|(k, _)| k == "twfwb://logo.png") {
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
    let mut shell = BrowserShell::new("twfwb://welcome", 1280.0, 800.0);
    let initial = shell.take_pending_gpu_images();
    assert_eq!(initial.len(), 1);
    assert_eq!(initial[0].0, "twfwb://logo.png");
    assert!(shell.gpu_uploaded_keys.contains("twfwb://logo.png"));

    shell.enable_async_network(None);
    shell.new_tab("twfwb://bench");
    for _ in 0..100 {
        if shell.poll_network() && !shell.active().is_loading {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(shell.active().url, "twfwb://bench");

    // Evict logo while active tab is twfwb://bench (which has no images),
    // then close the bench tab so twfwb://welcome becomes active again.
    shell.mark_gpu_evicted(&["twfwb://logo.png".to_string()]);
    assert!(!shell.gpu_uploaded_keys.contains("twfwb://logo.png"));

    shell.close_tab(1);
    assert_eq!(shell.tabs.len(), 1);
    assert_eq!(shell.active().url, "twfwb://welcome");

    let mut reuploaded = false;
    for _ in 0..100 {
        if shell.poll_network() {
            let pending = shell.take_pending_gpu_images();
            if pending.iter().any(|(k, _)| k == "twfwb://logo.png") {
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

    let mut shell = BrowserShell::new("twfwb://welcome", 1024.0, 768.0);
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
