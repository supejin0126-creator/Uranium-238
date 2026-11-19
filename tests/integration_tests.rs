use std::collections::HashMap;
use std::fs;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use twfwb::engine::{DisplayCommand, PageDocument};
use twfwb::font::FontAtlas;
use twfwb::gpu::{BatchBuffer, ViewportMetrics};
use twfwb::net;
use twfwb::shell::{BrowserShell, CHROME_TOP_HEIGHT, KeyAction, ShellAction, TAB_BAR_HEIGHT};
use twfwb::storage::BrowserStorage;

#[test]
fn builtin_pages_render_end_to_end() {
    for url in ["twfwb://welcome", "twfwb://bench", "twfwb://arch"] {
        let fetched = net::fetch_url(url).expect("built-in URL should fetch");
        let doc = PageDocument::render_page(&fetched.html, "", 1280.0, 800.0);
        let m = doc.metrics();

        assert!(!doc.title().is_empty(), "title missing for {url}");
        assert!(doc.dom_node_count() > 10, "too few DOM nodes for {url}");
        assert!(m.layout_boxes > 5, "too few layout boxes for {url}");
        assert!(!doc.display_list().is_empty(), "empty display list for {url}");
        assert!(doc.content_height() > 100.0, "content_height too small for {url}");
    }
}

#[test]
fn shell_navigation_history_and_tabs_work() {
    let mut shell = BrowserShell::new("twfwb://welcome", 1280.0, 800.0);
    assert_eq!(shell.tabs.len(), 1);
    assert_eq!(shell.active().url, "twfwb://welcome");
    assert!(!shell.active().can_go_back());

    shell.navigate("twfwb://bench");
    assert_eq!(shell.active().url, "twfwb://bench");
    assert!(shell.active().can_go_back());
    assert!(!shell.active().can_go_forward());

    assert!(shell.go_back());
    assert_eq!(shell.active().url, "twfwb://welcome");
    assert!(shell.active().can_go_forward());

    assert!(shell.go_forward());
    assert_eq!(shell.active().url, "twfwb://bench");

    shell.new_tab("twfwb://arch");
    assert_eq!(shell.tabs.len(), 2);
    assert_eq!(shell.active_tab, 1);
    assert_eq!(shell.active().url, "twfwb://arch");

    shell.switch_tab(0);
    assert_eq!(shell.active_tab, 0);
    assert_eq!(shell.active().url, "twfwb://bench");

    shell.close_tab(0);
    assert_eq!(shell.tabs.len(), 1);
    assert_eq!(shell.active().url, "twfwb://arch");
}

#[test]
fn shell_address_bar_typing_and_enter_navigates() {
    let mut shell = BrowserShell::new("twfwb://welcome", 1280.0, 800.0);
    shell.handle_key_action(KeyAction::FocusAddress);
    assert!(shell.address_focused);
    assert!(shell.address_selected_all);

    shell.handle_text_input("twfwb://arch");
    assert_eq!(shell.address_input, "twfwb://arch");

    shell.handle_key_action(KeyAction::Enter);
    assert!(!shell.address_focused);
    assert_eq!(shell.active().url, "twfwb://arch");
}

#[test]
fn shell_scroll_resize_and_link_hit_test_click() {
    let mut shell = BrowserShell::new("twfwb://bench", 1280.0, 720.0);
    let initial_h = shell.active().doc.content_height();
    assert!(initial_h > 720.0, "bench page should overflow 720px height");

    assert_eq!(shell.handle_scroll(-240.0), ShellAction::Redraw);
    assert!(shell.active().scroll_y > 0.0);

    shell.handle_resize(700.0, 600.0);
    assert_eq!(shell.viewport_w, 700.0);

    shell.navigate("twfwb://welcome");
    let link_text_rect = shell
        .active()
        .doc
        .display_list()
        .iter()
        .find_map(|cmd| match cmd {
            DisplayCommand::Text { rect, text, .. } if text.contains("Benchmark") => Some(*rect),
            _ => None,
        })
        .expect("welcome page should display Benchmark link text");

    let click_x = link_text_rect.x + (link_text_rect.width * 0.5).max(4.0);
    let click_y = CHROME_TOP_HEIGHT + link_text_rect.y + (link_text_rect.height * 0.5).max(4.0);

    let hit = shell
        .hit_test_at_screen(click_x, click_y)
        .expect("hit_test at link text center should succeed");
    assert_eq!(hit.href.as_deref(), Some("twfwb://bench"));

    shell.handle_click(click_x, click_y);
    assert_eq!(shell.active().url, "twfwb://bench");
}

#[test]
fn shell_frame_commands_flatten_into_gpu_batches() {
    let shell = BrowserShell::new("twfwb://welcome", 1280.0, 800.0);
    let cmds = shell.build_frame_commands();
    assert!(!cmds.is_empty());

    let pushes = cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PushClip { .. }))
        .count();
    let pops = cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PopClip))
        .count();
    assert_eq!(pushes, pops, "clip stack must be balanced");

    let mut atlas = FontAtlas::new();
    let mut batcher = BatchBuffer::new();
    let mut slots = HashMap::new();
    slots.insert("twfwb://logo.png".to_string(), 0usize);
    batcher.build_with_images(
        &cmds,
        &mut atlas,
        ViewportMetrics {
            logical_w: 1280.0,
            logical_h: 800.0,
            phys_w: 1280,
            phys_h: 800,
            scale_factor: 1.0,
        },
        Some(&slots),
    );
    assert!(!batcher.batches.is_empty());
    assert!(batcher.instances.len() > 30);

    let mut shell2 = shell;
    shell2.handle_click(220.0, TAB_BAR_HEIGHT * 0.5);
    assert_eq!(shell2.tabs.len(), 2);
}

#[test]
fn local_file_url_renders_with_external_css_and_image() {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("twfwb_ext_css_test_{}_{}", std::process::id(), ts));
    fs::create_dir_all(&dir).unwrap();

    let css_path = dir.join("theme.css");
    fs::write(
        &css_path,
        ":root { --card-bg: #123456; } .box { background-color: var(--card-bg); color: #f8fafc; padding: 12px; }",
    )
    .unwrap();

    let logo_bytes = net::fetch_bytes("twfwb://logo.png").unwrap().bytes;
    let img_path = dir.join("badge.png");
    fs::write(&img_path, &logo_bytes).unwrap();

    let html_path = dir.join("index.html");
    let html = r#"<!DOCTYPE html>
<html>
<head>
  <title>외부 스타일 &amp; 이미지 테스트</title>
  <link rel="stylesheet" href="theme.css" />
</head>
<body>
  <div class="box">
    <img src="badge.png" />
    <span>안녕하세요 External CSS!</span>
  </div>
</body>
</html>"#;
    fs::write(&html_path, html).unwrap();

    let url = format!("file:///{}", html_path.display().to_string().replace('\\', "/"));
    let mut shell = BrowserShell::new(&url, 1024.0, 768.0);
    assert_eq!(shell.active().title, "외부 스타일 & 이미지 테스트");

    let pending = shell.take_pending_gpu_images();
    assert_eq!(
        pending.len(),
        1,
        "badge.png should decode and queue ONCE under its resolved URL"
    );
    assert!(pending[0].0.starts_with("file:///") && pending[0].0.ends_with("/badge.png"));

    let has_raw_doc_cmd = shell
        .active()
        .doc
        .display_list()
        .iter()
        .any(|c| matches!(c, DisplayCommand::Image { src, .. } if src == "badge.png"));
    assert!(has_raw_doc_cmd);

    let frame_cmds = shell.build_frame_commands();
    let has_resolved_frame_cmd = frame_cmds
        .iter()
        .any(|c| matches!(c, DisplayCommand::Image { src, .. } if src == &pending[0].0));
    assert!(has_resolved_frame_cmd);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn phase2_form_input_and_submit_navigates_to_search() {
    let mut shell = BrowserShell::new("twfwb://welcome", 1280.0, 800.0);

    // Find the search input box rendered inside the welcome page
    let input_rect = shell
        .active()
        .doc
        .display_list()
        .iter()
        .find_map(|cmd| match cmd {
            DisplayCommand::Text { rect, text, .. } if text.contains("검색어") || text.contains("예: bench") => {
                Some(*rect)
            }
            _ => None,
        })
        .expect("welcome page search input placeholder must render");

    shell.handle_click(
        input_rect.x + 12.0,
        CHROME_TOP_HEIGHT + input_rect.y + 6.0,
    );
    assert!(shell.active().doc.focused_is_text_input());

    shell.handle_text_input("bench");
    shell.handle_key_action(KeyAction::Enter);
    assert!(
        shell.active().url.starts_with("twfwb://search?q=bench"),
        "expected form submit to twfwb://search?q=bench, got {}",
        shell.active().url
    );
}

#[test]
fn phase2_drag_selection_copy_and_find_in_page() {
    let mut shell = BrowserShell::new("twfwb://welcome", 1280.0, 800.0);

    let heading_rect = shell
        .active()
        .doc
        .display_list()
        .iter()
        .find_map(|cmd| match cmd {
            DisplayCommand::Text { rect, text, .. } if text.contains("tWFWB") => Some(*rect),
            _ => None,
        })
        .expect("heading text must exist");

    let sy = CHROME_TOP_HEIGHT + heading_rect.y + heading_rect.height * 0.5;
    shell.handle_mouse_down(heading_rect.x + 1.0, sy);
    shell.handle_mouse_move(heading_rect.x + heading_rect.width - 2.0, sy);
    shell.handle_mouse_up(heading_rect.x + heading_rect.width - 2.0, sy);

    assert!(!shell.selection_rects.is_empty());
    let copied = shell
        .copy_text_for_shortcut()
        .expect("dragged selection should provide copy text");
    assert!(copied.contains("tWFWB"));

    // Ctrl+F find-in-page
    shell.handle_key_action(KeyAction::FindInPage);
    shell.handle_text_input("Arena");
    assert!(!shell.find_matches.is_empty());
    let cmds = shell.build_frame_commands();
    assert!(cmds.len() > 20);
}

#[test]
fn phase2_persistent_bookmarks_history_and_async_worker_pool() {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("twfwb_shell_store_{}_{}", std::process::id(), ts));
    let _ = fs::remove_dir_all(&dir);

    {
        let store = BrowserStorage::open_in(dir.clone());
        let mut shell = BrowserShell::with_storage("twfwb://welcome", 1280.0, 800.0, store);
        assert!(shell.toggle_bookmark_active());
        shell.enable_async_network(None);
        shell.navigate_or_async("twfwb://arch");

        let mut loaded = false;
        for _ in 0..100 {
            if shell.poll_network() && shell.active().url == "twfwb://arch" && !shell.active().is_loading {
                loaded = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(loaded, "async worker pool should load twfwb://arch");
        assert!(!shell.take_pending_gpu_images().is_empty());
    }

    let reopened = BrowserStorage::open_in(dir.clone());
    assert_eq!(reopened.bookmarks().len(), 1);
    assert_eq!(reopened.bookmarks()[0].url, "twfwb://welcome");
    assert!(reopened.history().iter().any(|h| h.url == "twfwb://arch"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn phase2_paste_into_input_and_textarea_and_submit() {
    let html = r#"<!DOCTYPE html>
<html><body>
  <form action="twfwb://search" method="GET">
    <textarea name="q" placeholder="메모 입력"></textarea>
    <button type="submit">제출</button>
  </form>
</body></html>"#;
    let mut shell = BrowserShell::new("twfwb://welcome", 1024.0, 768.0);
    shell.active_mut().doc = PageDocument::render_page(html, "", 1024.0, 700.0);

    let area_rect = shell
        .active()
        .doc
        .display_list()
        .iter()
        .find_map(|c| match c {
            DisplayCommand::Text { rect, text, .. } if text.contains("메모 입력") => Some(*rect),
            _ => None,
        })
        .expect("textarea placeholder should render");

    shell.handle_click(area_rect.x + 8.0, CHROME_TOP_HEIGHT + area_rect.y + 6.0);
    assert!(shell.active().doc.focused_is_text_input());

    shell.handle_key_action(KeyAction::Paste("한글Paste".to_string()));
    let has_pasted = shell.active().doc.display_list().iter().any(|c| {
        matches!(c, DisplayCommand::Text { text, .. } if text.contains("한글Paste"))
    });
    assert!(has_pasted);

    // Click submit button
    let btn_rect = shell
        .active()
        .doc
        .display_list()
        .iter()
        .find_map(|c| match c {
            DisplayCommand::Text { rect, text, .. } if text == "제출" => Some(*rect),
            _ => None,
        })
        .expect("submit button should render");
    shell.handle_click(btn_rect.x + 8.0, CHROME_TOP_HEIGHT + btn_rect.y + 6.0);
    assert!(shell.active().url.contains("twfwb://search?q="));
}

#[test]
fn phase2_image_aspect_ratio_relayout_and_colspan_table() {
    let img_html = r#"<!DOCTYPE html>
<html><body style="margin:0;">
  <img src="wide.png" style="width: 120px;" />
</body></html>"#;
    let mut doc = PageDocument::render_page(img_html, "", 800.0, 600.0);
    let mut sizes = HashMap::new();
    sizes.insert("wide.png".to_string(), (240u32, 120u32));
    assert!(doc.update_image_sizes(&sizes, 800.0, 600.0));
    let img_rect = doc
        .display_list()
        .iter()
        .find_map(|c| match c {
            DisplayCommand::Image { rect, src, .. } if src == "wide.png" => Some(*rect),
            _ => None,
        })
        .expect("image command must exist");
    assert!((img_rect.width - 120.0).abs() < 0.5);
    assert!((img_rect.height - 60.0).abs() < 0.5);

    // Empty bookmarks table uses <td colspan="3"> across full width
    let mut shell = BrowserShell::new("twfwb://bookmarks", 1024.0, 768.0);
    let empty_row_text = shell
        .active()
        .doc
        .display_list()
        .iter()
        .find_map(|c| match c {
            DisplayCommand::Text { rect, text, .. } if text.contains("저장된 북마크가 없습니다") => {
                Some(*rect)
            }
            _ => None,
        })
        .expect("bookmarks empty state row should render");
    assert!(
        empty_row_text.width > 350.0,
        "colspan=3 cell text should span across columns, got width={}",
        empty_row_text.width
    );
    shell.navigate("twfwb://history");
    assert!(shell.active().title.contains("History"));
}
