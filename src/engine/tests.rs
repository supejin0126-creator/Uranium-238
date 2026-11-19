use super::*;

#[test]
fn full_pipeline_render_relayout_and_hit_test() {
    let html = r#"<!DOCTYPE html>
    <html>
      <head>
        <title>tWFWB — 세계 최고속 브라우저</title>
        <style>
          body { margin: 0; font-size: 16px; background: #f8fafc; color: #0f172a; }
          .container { max-width: 900px; margin: 0 auto; padding: 24px; }
          .header { display: flex; justify-content: space-between; align-items: center; background: #0f172a; color: #ffffff; padding: 16px; border-radius: 8px; }
          .links { display: flex; gap: 12px; }
          .links a { color: #38bdf8; text-decoration: none; font-weight: bold; }
          .hidden { display: none; }
        </style>
      </head>
      <body>
        <div class="container">
          <div class="header">
            <div class="logo">tWFWB</div>
            <div class="links">
              <a href="twfwb://bench">벤치마크</a>
              <a href="twfwb://arch">아키텍처</a>
            </div>
          </div>
          <p>안녕하세요! Custom Rust browser engine with <a href="twfwb://welcome">Home Link</a> inside paragraph.</p>
          <div class="hidden">Should not render</div>
        </div>
      </body>
    </html>"#;

    let mut doc = PageDocument::render_page(html, "p { font-size: 18px; }", 1280.0, 720.0);
    assert_eq!(doc.title(), "tWFWB — 세계 최고속 브라우저");
    assert!(doc.dom_node_count() > 10);
    assert!(doc.content_height() >= 720.0);
    assert!(doc.metrics().display_commands > 0);
    assert_eq!(doc.metrics().dom_nodes, doc.dom_node_count());

    assert!(!doc
        .display_list()
        .iter()
        .any(|cmd| matches!(cmd, DisplayCommand::Text { text, .. } if text.contains("Should not render"))));

    let home_rect = doc
        .display_list()
        .iter()
        .find_map(|cmd| match cmd {
            DisplayCommand::Text { rect, text, .. } if text.contains("Home") => Some(*rect),
            _ => None,
        })
        .expect("Home Link text command present");

    let hit = doc
        .hit_test(home_rect.x + 2.0, home_rect.y + 2.0)
        .expect("hit_test should hit Home Link");
    assert_eq!(hit.tag, "a");
    assert_eq!(hit.href.as_deref(), Some("twfwb://welcome"));
    assert_eq!(hit.text, "Home Link");

    doc.relayout(360.0, 640.0);
    assert!(doc.content_height() >= 640.0);
    assert!(!doc.display_list().is_empty());
}

#[test]
fn phase2_subresources_hover_focus_forms_find_and_selection() {
    let html = r#"<!DOCTYPE html>
    <html>
      <head>
        <link rel="stylesheet" href="theme.css" />
        <link rel="icon" href="favicon.ico" />
        <style>
          :root { --bg: #0f172a; }
          body { margin: 0; padding: 16px; background: var(--bg); color: #f8fafc; }
          a.btn { color: #38bdf8; }
          a.btn:hover { color: #facc15; }
          @media (max-width: 600px) { .resp { display: none; } }
        </style>
      </head>
      <body>
        <img src="twfwb://logo.png" />
        <a class="btn" href="twfwb://bench">Go Bench</a>
        <div class="resp">DesktopOnly</div>
        <form action="twfwb://search" method="get">
          <input type="text" name="q" value="rust" />
          <input type="password" name="pw" value="secret" />
          <textarea name="notes">hi</textarea>
          <input type="hidden" name="src" value="box" />
          <input type="submit" name="go" value="Search" />
        </form>
      </body>
    </html>"#;

    assert_eq!(
        PageDocument::extract_external_stylesheets(html),
        vec!["theme.css"]
    );

    let mut doc = PageDocument::render_page(html, "", 1024.0, 768.0);
    assert_eq!(doc.extract_image_sources(), vec!["twfwb://logo.png"]);

    let mut img_sizes = HashMap::new();
    img_sizes.insert("twfwb://logo.png".into(), (64, 64));
    assert!(doc.update_image_sizes(&img_sizes, 1024.0, 768.0));
    assert!(!doc.update_image_sizes(&img_sizes, 1024.0, 768.0));

    // Hover & pointer cursor on link
    let link_rect = doc
        .display_list()
        .iter()
        .find_map(|c| match c {
            DisplayCommand::Text { rect, text, .. } if text == "Go Bench" => Some(*rect),
            _ => None,
        })
        .unwrap();
    assert!(doc.cursor_is_pointer_at(link_rect.x + 2.0, link_rect.y + 2.0, 0.0));
    assert!(doc.set_hover_at(link_rect.x + 2.0, link_rect.y + 2.0, 0.0));
    assert!(!doc.set_hover_at(link_rect.x + 4.0, link_rect.y + 2.0, 0.0));
    assert!(doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, color, .. }
            if text == "Go Bench" && *color == Color::rgb(0xfa, 0xcc, 0x15)
    )));

    // Focus text input, type Korean + ASCII, cursor navigation, Enter submits form
    let q_hit = doc
        .display_list()
        .iter()
        .find_map(|c| match c {
            DisplayCommand::Text { rect, text, .. } if text == "rust" => {
                doc.hit_test(rect.x + 2.0, rect.y + 2.0)
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(q_hit.tag, "input");
    assert!(doc.focus_node(Some(q_hit.node_id)));
    assert!(doc.focused_is_text_input());
    assert!(doc.handle_focused_text_input('웹'));
    assert_eq!(doc.handle_focused_key(InputKey::Left), None);
    assert!(doc.handle_focused_text_input('!'));
    let sub = doc.handle_focused_key(InputKey::Enter).expect("Enter submits form");
    assert_eq!(sub.action, "twfwb://search");
    assert_eq!(sub.method, "GET");
    assert!(sub.params.contains(&("q".into(), "rust!웹".into())));
    assert!(sub.params.contains(&("pw".into(), "secret".into())));
    assert!(sub.params.contains(&("notes".into(), "hi".into())));
    assert!(sub.params.contains(&("src".into(), "box".into())));

    // Password masking in display list
    assert!(doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, .. } if text == "••••••"
    )));

    // Responsive @media on relayout
    doc.relayout(500.0, 768.0);
    assert!(!doc
        .display_list()
        .iter()
        .any(|c| matches!(c, DisplayCommand::Text { text, .. } if text.contains("DesktopOnly"))));

    // Find-in-page + drag selection
    let matches = doc.find_text_matches("bench");
    assert_eq!(matches.len(), 1);
    let (sel_rects, sel_txt) = doc.select_text_in_range(
        matches[0].rect.x - 1.0,
        matches[0].rect.y + 2.0,
        matches[0].rect.x + matches[0].rect.width + 1.0,
        matches[0].rect.y + 2.0,
    );
    assert!(!sel_rects.is_empty());
    assert!(sel_txt.contains("Bench"));
}

#[test]
fn hover_state_at_and_stylesheet_precheck_fast_paths() {
    assert!(PageDocument::extract_external_stylesheets("<div>no links</div>").is_empty());
    assert_eq!(
        PageDocument::extract_external_stylesheets(
            r#"<LINK rel="stylesheet" href="app.css">"#
        ),
        vec!["app.css".to_owned()]
    );

    let html = r#"
        <html><head><style>
            body { margin: 0; }
            .box { width: 120px; height: 40px; }
            .plain { width: 120px; height: 40px; }
            .btn { display: inline-block; padding: 6px 12px; color: #111111; }
            .btn:hover { color: #ef4444; }
        </style></head>
        <body>
            <div class="box">Box</div>
            <p class="plain">Plain</p>
            <a class="btn" href="twfwb://bench">Go</a>
        </body></html>
    "#;
    let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);

    // Moving between elements that cannot match any :hover rule returns visual_changed=false
    let (changed1, ptr1, href1) = doc.hover_state_at(10.0, 10.0, 0.0);
    assert!(!changed1);
    assert!(!ptr1);
    assert_eq!(href1, None);

    let (changed2, ptr2, href2) = doc.hover_state_at(10.0, 50.0, 0.0);
    assert!(!changed2);
    assert!(!ptr2);
    assert_eq!(href2, None);

    // Moving onto the link returns visual_changed=true, cursor_is_pointer=true, href=Some(...)
    let link_rect: Rect = *doc
        .display_list()
        .iter()
        .find_map(|c| match c {
            DisplayCommand::Text { rect, text, .. } if text == "Go" => Some(rect),
            _ => None,
        })
        .unwrap();
    let (changed3, ptr3, href3) = doc.hover_state_at(link_rect.x + 2.0, link_rect.y + 2.0, 0.0);
    assert!(changed3);
    assert!(ptr3);
    assert_eq!(href3.as_deref(), Some("twfwb://bench"));
    assert!(doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, color, .. }
            if text == "Go" && *color == Color::rgb(0xef, 0x44, 0x44)
    )));

    // Staying on the same link returns visual_changed=false while preserving ptr + href
    let (changed4, ptr4, href4) = doc.hover_state_at(link_rect.x + 3.0, link_rect.y + 2.0, 0.0);
    assert!(!changed4);
    assert!(ptr4);
    assert_eq!(href4.as_deref(), Some("twfwb://bench"));

    // Leaving link triggers visual_changed=true back to unhovered state
    let (changed5, ptr5, href5) = doc.hover_state_at(10.0, 10.0, 0.0);
    assert!(changed5);
    assert!(!ptr5);
    assert_eq!(href5, None);
    assert!(doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, color, .. }
            if text == "Go" && *color == Color::rgb(0x11, 0x11, 0x11)
    )));
}

#[test]
fn inner_overflow_scroll_and_interactive_checkbox_radio_select_pipeline() {
    let html = r#"
        <html><head><style>
            body { margin: 0; padding: 10px; }
            .scroller { width: 280px; height: 80px; overflow: auto; }
            .row { height: 40px; }
            input:checked { border-color: #10b981; }
        </style></head>
        <body>
            <div class="scroller">
                <div class="row"><a href="twfwb://r1">RowOne</a></div>
                <div class="row"><a href="twfwb://r2">RowTwo</a></div>
                <div class="row"><a href="twfwb://r3">RowThree</a></div>
                <div class="row"><a href="twfwb://r4">RowFour</a></div>
            </div>
            <form action="twfwb://search" method="GET">
                <input type="checkbox" name="chk" value="yes" />
                <input type="radio" name="grp" value="a" checked />
                <input type="radio" name="grp" value="b" />
                <select name="sel">
                    <option value="fast">Fast</option>
                    <option value="ultra">Ultra</option>
                </select>
                <button type="submit">Go</button>
            </form>
        </body></html>
    "#;
    let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);

    // At scroll=0, top row is at (20, 20), and scrolling UP (delta < 0) returns false
    assert!(!doc.scroll_element_at(40.0, 30.0, 0.0, -20.0));
    assert_eq!(
        doc.hit_test_viewport(30.0, 20.0, 0.0)
            .and_then(|h| h.href),
        Some("twfwb://r1".to_owned())
    );

    // Scroll down 80px inside .scroller -> RowThree moves to (y ~ 20)!
    assert!(doc.scroll_element_at(40.0, 30.0, 0.0, 80.0));
    assert_eq!(
        doc.hit_test_viewport(30.0, 20.0, 0.0)
            .and_then(|h| h.href),
        Some("twfwb://r3".to_owned())
    );
    // Clamps cleanly and returns false once at bottom
    doc.scroll_element_at(40.0, 30.0, 0.0, 500.0);
    assert!(!doc.scroll_element_at(40.0, 30.0, 0.0, 50.0));

    // Find checkbox, radio b, select, and submit button nodes
    let mut chk_id = None;
    let mut rad_b_id = None;
    let mut sel_id = None;
    let mut btn_id = None;
    for i in 0..doc.dom_node_count() {
        if let Some(el) = doc.dom.node(NodeId(i)).as_element() {
            match el.tag.as_str() {
                "input" if el.attr("type") == Some("checkbox") => chk_id = Some(i),
                "input" if el.attr("type") == Some("radio") && el.attr("value") == Some("b") => {
                    rad_b_id = Some(i);
                }
                "select" => sel_id = Some(i),
                "button" => btn_id = Some(i),
                _ => {}
            }
        }
    }
    let (chk_id, rad_b_id, sel_id, btn_id) =
        (chk_id.unwrap(), rad_b_id.unwrap(), sel_id.unwrap(), btn_id.unwrap());

    assert!(doc.activate_control(chk_id));
    assert!(doc.activate_control(rad_b_id));
    assert!(doc.activate_control(sel_id));
    assert!(!doc.activate_control(btn_id));

    // Select renders "Ultra ▾" and checkbox has :checked border + checkmark Line
    assert!(doc
        .display_list()
        .iter()
        .any(|c| matches!(c, DisplayCommand::Text { text, .. } if text == "Ultra ▾")));
    assert!(doc
        .display_list()
        .iter()
        .any(|c| matches!(c, DisplayCommand::Line { .. })));

    let sub = doc.submit_form_for_node(btn_id).unwrap();
    assert!(sub.params.contains(&("chk".into(), "yes".into())));
    assert!(sub.params.contains(&("grp".into(), "b".into())));
    assert!(!sub.params.contains(&("grp".into(), "a".into())));
    assert!(sub.params.contains(&("sel".into(), "ultra".into())));
}
