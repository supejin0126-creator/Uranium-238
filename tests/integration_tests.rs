use std::collections::HashMap;
use std::fs;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use uranium_238::engine::{DisplayCommand, PageDocument};
use uranium_238::font::FontAtlas;
use uranium_238::gpu::{BatchBuffer, ViewportMetrics};
use uranium_238::net;
use uranium_238::shell::{BrowserShell, CHROME_TOP_HEIGHT, KeyAction, ShellAction, TAB_BAR_HEIGHT};
use uranium_238::storage::BrowserStorage;

#[test]
fn builtin_pages_render_end_to_end() {
    for url in ["uranium://welcome", "uranium://bench", "uranium://arch"] {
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
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    assert_eq!(shell.tabs.len(), 1);
    assert_eq!(shell.active().url, "uranium://welcome");
    assert!(!shell.active().can_go_back());

    shell.navigate("uranium://bench");
    assert_eq!(shell.active().url, "uranium://bench");
    assert!(shell.active().can_go_back());
    assert!(!shell.active().can_go_forward());

    assert!(shell.go_back());
    assert_eq!(shell.active().url, "uranium://welcome");
    assert!(shell.active().can_go_forward());

    assert!(shell.go_forward());
    assert_eq!(shell.active().url, "uranium://bench");

    shell.new_tab("uranium://arch");
    assert_eq!(shell.tabs.len(), 2);
    assert_eq!(shell.active_tab, 1);
    assert_eq!(shell.active().url, "uranium://arch");

    shell.switch_tab(0);
    assert_eq!(shell.active_tab, 0);
    assert_eq!(shell.active().url, "uranium://bench");

    shell.close_tab(0);
    assert_eq!(shell.tabs.len(), 1);
    assert_eq!(shell.active().url, "uranium://arch");
}

#[test]
fn shell_address_bar_typing_and_enter_navigates() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    shell.handle_key_action(KeyAction::FocusAddress);
    assert!(shell.address_focused);
    assert!(shell.address_selected_all);

    shell.handle_text_input("uranium://arch");
    assert_eq!(shell.address_input, "uranium://arch");

    shell.handle_key_action(KeyAction::Enter);
    assert!(!shell.address_focused);
    assert_eq!(shell.active().url, "uranium://arch");
}

#[test]
fn shell_scroll_resize_and_link_hit_test_click() {
    let mut shell = BrowserShell::new("uranium://bench", 1280.0, 720.0);
    let initial_h = shell.active().doc.content_height();
    assert!(initial_h > 720.0, "bench page should overflow 720px height");

    assert_eq!(shell.handle_scroll(-240.0), ShellAction::Redraw);
    assert!(shell.active().scroll_y > 0.0);

    shell.handle_resize(700.0, 600.0);
    assert_eq!(shell.viewport_w, 700.0);

    shell.navigate("uranium://welcome");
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
    assert_eq!(hit.href.as_deref(), Some("uranium://bench"));

    shell.handle_click(click_x, click_y);
    assert_eq!(shell.active().url, "uranium://bench");
}

#[test]
fn shell_frame_commands_flatten_into_gpu_batches() {
    let shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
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
    slots.insert("uranium://logo.png".to_string(), 0usize);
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
    let dir = std::env::temp_dir().join(format!("uranium_ext_css_test_{}_{}", std::process::id(), ts));
    fs::create_dir_all(&dir).unwrap();

    let css_path = dir.join("theme.css");
    fs::write(
        &css_path,
        ":root { --card-bg: #123456; } .box { background-color: var(--card-bg); color: #f8fafc; padding: 12px; }",
    )
    .unwrap();

    let logo_bytes = net::fetch_bytes("uranium://logo.png").unwrap().bytes;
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
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);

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
        shell.active().url.starts_with("uranium://search?q=bench"),
        "expected form submit to uranium://search?q=bench, got {}",
        shell.active().url
    );
}

#[test]
fn phase2_drag_selection_copy_and_find_in_page() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);

    let heading_rect = shell
        .active()
        .doc
        .display_list()
        .iter()
        .find_map(|cmd| match cmd {
            DisplayCommand::Text { rect, text, .. } if text.contains("Uranium-238") => Some(*rect),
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
    assert!(copied.contains("Uranium-238"));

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
    let dir = std::env::temp_dir().join(format!("uranium_shell_store_{}_{}", std::process::id(), ts));
    let _ = fs::remove_dir_all(&dir);

    {
        let store = BrowserStorage::open_in(dir.clone());
        let mut shell = BrowserShell::with_storage("uranium://welcome", 1280.0, 800.0, store);
        assert!(shell.toggle_bookmark_active());
        shell.enable_async_network(None);
        shell.navigate_or_async("uranium://arch");

        let mut loaded = false;
        for _ in 0..100 {
            if shell.poll_network() && shell.active().url == "uranium://arch" && !shell.active().is_loading {
                loaded = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(loaded, "async worker pool should load uranium://arch");
        assert!(!shell.take_pending_gpu_images().is_empty());
    }

    let reopened = BrowserStorage::open_in(dir.clone());
    assert_eq!(reopened.bookmarks().len(), 1);
    assert_eq!(reopened.bookmarks()[0].url, "uranium://welcome");
    assert!(reopened.history().iter().any(|h| h.url == "uranium://arch"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn phase2_paste_into_input_and_textarea_and_submit() {
    let html = r#"<!DOCTYPE html>
<html><body>
  <form action="uranium://search" method="GET">
    <textarea name="q" placeholder="메모 입력"></textarea>
    <button type="submit">제출</button>
  </form>
</body></html>"#;
    let mut shell = BrowserShell::new("uranium://welcome", 1024.0, 768.0);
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
    assert!(shell.active().url.contains("uranium://search?q="));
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
    let mut shell = BrowserShell::new("uranium://bookmarks", 1024.0, 768.0);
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
    shell.navigate("uranium://history");
    assert!(shell.active().title.contains("History"));
}

#[test]
fn uranium_lab_renders_grid_calc_shaders_svg_and_batches_on_gpu() {
    let shell = BrowserShell::new("uranium://lab", 1280.0, 800.0);
    assert!(shell.active().title.contains("Lab"));

    let dl = shell.active().doc.display_list();
    assert!(
        dl.iter()
            .any(|c| matches!(c, DisplayCommand::LinearGradient { .. })),
        "uranium://lab must emit LinearGradient commands"
    );
    assert!(
        dl.iter()
            .any(|c| matches!(c, DisplayCommand::BoxShadow { .. })),
        "uranium://lab must emit BoxShadow commands"
    );
    assert!(
        dl.iter().any(|c| matches!(c, DisplayCommand::Circle { .. })),
        "uranium://lab inline SVG must emit Circle commands"
    );
    assert!(
        dl.iter().any(|c| matches!(c, DisplayCommand::Line { .. })),
        "uranium://lab inline SVG must emit Line commands"
    );

    // Verify 3-column CSS Grid cards align horizontally on row 1
    let find_text_rect = |needle: &str| {
        dl.iter()
            .find_map(|c| match c {
                DisplayCommand::Text { rect, text, .. } if text.contains(needle) => Some(*rect),
                _ => None,
            })
            .unwrap_or_else(|| panic!("expected text containing '{needle}' on uranium://lab"))
    };
    let card1 = find_text_rect("1. CSS Grid");
    let card2 = find_text_rect("2. Inline Vector");
    let card3 = find_text_rect("3. Inner Scroll");
    assert!(
        card2.x > card1.x + 100.0 && card3.x > card2.x + 100.0,
        "repeat(3, 1fr) cards should lay out into 3 columns: x1={} x2={} x3={}",
        card1.x,
        card2.x,
        card3.x
    );
    assert!(
        (card1.y - card2.y).abs() < 12.0 && (card2.y - card3.y).abs() < 12.0,
        "grid row 1 cards should share baseline"
    );

    // Flatten full frame into GPU instances and verify shader modes 4, 5, 6, 7 are emitted
    let frame_cmds = shell.build_frame_commands();
    let pushes = frame_cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PushClip { .. } | DisplayCommand::PushRoundedClip { .. }))
        .count();
    let pops = frame_cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PopClip))
        .count();
    assert_eq!(pushes, pops, "clip stack must stay balanced on uranium://lab");

    let mut atlas = FontAtlas::new();
    let mut batcher = BatchBuffer::new();
    batcher.build(
        &frame_cmds,
        &mut atlas,
        ViewportMetrics {
            logical_w: 1280.0,
            logical_h: 800.0,
            phys_w: 1280,
            phys_h: 800,
            scale_factor: 1.0,
        },
    );
    assert!(batcher.instances.iter().any(|i| i.params[0] == 4.0));
    assert!(batcher.instances.iter().any(|i| i.params[0] == 5.0));
    assert!(batcher.instances.iter().any(|i| i.params[0] == 6.0));
    assert!(batcher.instances.iter().any(|i| i.params[0] == 7.0));

    // Welcome page links directly to uranium://lab
    let welcome = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    let has_lab_link = welcome
        .active()
        .doc
        .display_list()
        .iter()
        .any(|c| matches!(c, DisplayCommand::Text { text, .. } if text.contains("Modern CSS")));
    assert!(has_lab_link, "uranium://welcome must link to uranium://lab");
}

#[test]
fn inner_overflow_scroll_and_fallback_to_outer_page() {
    let html = r#"<!DOCTYPE html>
<html><body style="margin: 0; padding: 16px;">
  <div style="width: 320px; height: 90px; overflow: auto; border: 1px solid #334155;">
    <p>Row Alpha 01</p><p>Row Beta 02</p><p>Row Gamma 03</p>
    <p>Row Delta 04</p><p>Row Epsilon 05</p><p>Row Zeta 06</p>
    <p>Row Eta 07</p><p>Row Theta 08</p><p>Row Iota 09</p>
  </div>
  <div style="height: 1400px; background-color: #1e293b;">Tall Outer Spacer</div>
</body></html>"#;

    let mut shell = BrowserShell::new("uranium://welcome", 1024.0, 768.0);
    shell.active_mut().doc = PageDocument::render_page(html, "", 1024.0, 666.0);

    let y_before = shell
        .active()
        .doc
        .display_list()
        .iter()
        .find_map(|c| match c {
            DisplayCommand::Text { rect, text, .. } if text.contains("Row Alpha 01") => Some(rect.y),
            _ => None,
        })
        .expect("Row Alpha 01 must render");

    shell.handle_mouse_move(60.0, CHROME_TOP_HEIGHT + 45.0);
    assert_eq!(shell.handle_scroll(-60.0), ShellAction::Redraw);
    assert_eq!(shell.active().scroll_y, 0.0);

    let y_after = shell
        .active()
        .doc
        .display_list()
        .iter()
        .find_map(|c| match c {
            DisplayCommand::Text { rect, text, .. } if text.contains("Row Alpha 01") => Some(rect.y),
            _ => None,
        })
        .expect("Row Alpha 01 must remain in display list");
    assert!(y_after < y_before - 10.0);

    for _ in 0..20 {
        shell.handle_scroll(-120.0);
    }
    assert!(shell.active().scroll_y > 0.0);
}

#[test]
fn checkbox_radio_select_interactive_controls_and_submit() {
    let html = r#"<!DOCTYPE html>
<html><body style="margin: 0; padding: 20px;">
  <form action="uranium://search" method="GET">
    <div style="display: flex; align-items: center; gap: 10px; margin-bottom: 12px;">
      <span>CHK_ROW</span><input type="checkbox" name="opt" value="yes" />
    </div>
    <div style="display: flex; align-items: center; gap: 10px; margin-bottom: 12px;">
      <span>RADA_ROW</span><input type="radio" name="mode" value="a" checked />
    </div>
    <div style="display: flex; align-items: center; gap: 10px; margin-bottom: 12px;">
      <span>RADB_ROW</span><input type="radio" name="mode" value="b" />
    </div>
    <div style="display: flex; align-items: center; gap: 10px; margin-bottom: 12px;">
      <span>SEL_ROW</span>
      <select name="tier">
        <option value="fast">Fast</option>
        <option value="ultra">Ultra</option>
      </select>
    </div>
    <button type="submit">SendForm</button>
  </form>
</body></html>"#;

    let mut shell = BrowserShell::new("uranium://welcome", 1024.0, 768.0);
    shell.active_mut().doc = PageDocument::render_page(html, "", 1024.0, 666.0);

    // Find control center on the same flex row immediately to the right of its label text
    let find_control_center = |sh: &BrowserShell, label: &str| {
        let dl = sh.active().doc.display_list();
        let lbl = dl
            .iter()
            .find_map(|c| match c {
                DisplayCommand::Text { rect, text, .. } if text == label => Some(*rect),
                _ => None,
            })
            .unwrap_or_else(|| panic!("label '{label}' must render"));
        let min_x = lbl.x + lbl.width + 2.0;
        let row_cy = lbl.y + lbl.height * 0.5;
        dl.iter()
            .find_map(|c| match c {
                DisplayCommand::SolidRect { rect, .. } | DisplayCommand::Border { rect, .. }
                    if rect.x >= min_x && (rect.y + rect.height * 0.5 - row_cy).abs() <= 14.0 =>
                {
                    Some((rect.x + rect.width * 0.5, CHROME_TOP_HEIGHT + rect.y + rect.height * 0.5))
                }
                DisplayCommand::Circle { cx, cy, .. }
                    if *cx >= min_x && (*cy - row_cy).abs() <= 14.0 =>
                {
                    Some((*cx, CHROME_TOP_HEIGHT + *cy))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("control box to right of '{label}' must render"))
    };

    let (chk_x, chk_y) = find_control_center(&shell, "CHK_ROW");
    let (rad_x, rad_y) = find_control_center(&shell, "RADB_ROW");
    let (sel_x, sel_y) = find_control_center(&shell, "SEL_ROW");

    shell.handle_click(chk_x, chk_y);
    shell.handle_click(rad_x, rad_y);
    shell.handle_click(sel_x, sel_y);

    // Verify <select> now displays "Ultra" in the updated display list
    let select_cycled = shell
        .active()
        .doc
        .display_list()
        .iter()
        .any(|c| matches!(c, DisplayCommand::Text { text, .. } if text.contains("Ultra")));
    assert!(select_cycled, "clicking <select> should cycle visible option to Ultra");

    let btn_rect = shell
        .active()
        .doc
        .display_list()
        .iter()
        .find_map(|c| match c {
            DisplayCommand::Text { rect, text, .. } if text == "SendForm" => Some(*rect),
            _ => None,
        })
        .expect("submit button must render");
    shell.handle_click(btn_rect.x + 8.0, CHROME_TOP_HEIGHT + btn_rect.y + 6.0);

    let submitted = &shell.active().url;
    assert!(submitted.contains("opt=yes"), "checked checkbox missing: {submitted}");
    assert!(
        submitted.contains("mode=b") && !submitted.contains("mode=a"),
        "radio group exclusivity failed: {submitted}"
    );
    assert!(submitted.contains("tier=ultra"), "cycled <select> missing: {submitted}");

    // Verify uranium://search echoes submitted parameters in HTML
    let echoed = shell.active().doc.display_list().iter().any(|c| {
        matches!(c, DisplayCommand::Text { text, .. } if text.contains("tier=ultra"))
    });
    assert!(echoed, "uranium://search must echo submitted form parameters");
}
