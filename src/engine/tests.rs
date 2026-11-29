use super::*;

#[test]
fn full_pipeline_render_relayout_and_hit_test() {
    let html = r#"<!DOCTYPE html>
    <html>
      <head>
        <title>Uranium-238 — 세계 최고속 브라우저</title>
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
            <div class="logo">Uranium-238</div>
            <div class="links">
              <a href="uranium://bench">벤치마크</a>
              <a href="uranium://arch">아키텍처</a>
            </div>
          </div>
          <p>안녕하세요! Custom Rust browser engine with <a href="uranium://welcome">Home Link</a> inside paragraph.</p>
          <div class="hidden">Should not render</div>
        </div>
      </body>
    </html>"#;

    let mut doc = PageDocument::render_page(html, "p { font-size: 18px; }", 1280.0, 720.0);
    assert_eq!(doc.title(), "Uranium-238 — 세계 최고속 브라우저");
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
    assert_eq!(hit.href.as_deref(), Some("uranium://welcome"));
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
        <img src="uranium://logo.png" />
        <a class="btn" href="uranium://bench">Go Bench</a>
        <div class="resp">DesktopOnly</div>
        <form action="uranium://search" method="get">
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
    assert_eq!(doc.extract_image_sources(), vec!["uranium://logo.png"]);

    let mut img_sizes = HashMap::new();
    img_sizes.insert("uranium://logo.png".into(), (64, 64));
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
    assert_eq!(sub.action, "uranium://search");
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
            <a class="btn" href="uranium://bench">Go</a>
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
    assert_eq!(href3.as_deref(), Some("uranium://bench"));
    assert!(doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, color, .. }
            if text == "Go" && *color == Color::rgb(0xef, 0x44, 0x44)
    )));

    // Staying on the same link returns visual_changed=false while preserving ptr + href
    let (changed4, ptr4, href4) = doc.hover_state_at(link_rect.x + 3.0, link_rect.y + 2.0, 0.0);
    assert!(!changed4);
    assert!(ptr4);
    assert_eq!(href4.as_deref(), Some("uranium://bench"));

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
                <div class="row"><a href="uranium://r1">RowOne</a></div>
                <div class="row"><a href="uranium://r2">RowTwo</a></div>
                <div class="row"><a href="uranium://r3">RowThree</a></div>
                <div class="row"><a href="uranium://r4">RowFour</a></div>
            </div>
            <form action="uranium://search" method="GET">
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
        Some("uranium://r1".to_owned())
    );

    // Scroll down 80px inside .scroller -> RowThree moves to (y ~ 20)!
    assert!(doc.scroll_element_at(40.0, 30.0, 0.0, 80.0));
    assert_eq!(
        doc.hit_test_viewport(30.0, 20.0, 0.0)
            .and_then(|h| h.href),
        Some("uranium://r3".to_owned())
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

#[test]
fn devtools_inspection_and_dom_cap_pipeline() {
    let mut html = String::from(
        r#"<html><head><style>
            body { margin: 0; padding: 0; font-size: 16px; }
            #hero {
                width: 240px;
                height: 40px;
                margin: 10px;
                padding: 12px;
                border: 2px solid #0ea5e9;
                color: #0f172a;
                box-shadow: 0 8px 16px 2px #1d4ed8;
                background: linear-gradient(135deg, #1d4ed8, #0891b2);
            }
            #scrollbox {
                width: 240px;
                height: 60px;
                overflow: auto;
                margin: 0 10px;
            }
            .spacer { height: 100px; }
            #inner-target { height: 40px; background: #22c55e; }
        </style></head><body>
            <div id="hero" class="card active">Hero Title</div>
            <div id="scrollbox">
                <div class="spacer">Spacer</div>
                <div id="inner-target">Inner Target</div>
            </div>
            <div id="many">"#,
    );
    for i in 0..650 {
        html.push_str(&format!("<span class=\"extra\">n{i}</span>"));
    }
    html.push_str("</div></body></html>");

    let mut doc = PageDocument::render_page(&html, "", 1024.0, 768.0);

    // 1. DOM tree snapshot is strictly capped at 500 nodes and every node resolves cleanly
    let tree = doc.inspect_dom_tree();
    assert_eq!(tree.len(), 500, "inspect_dom_tree must cap at 500 nodes");
    assert_eq!(tree[0].depth, 0);
    assert!(tree[0].label.starts_with("<html"));
    assert!(tree
        .iter()
        .any(|n| n.label.contains("<div#hero.card.active>")));
    for entry in tree.iter().take(20) {
        assert!(doc.inspect_node(entry.node_id).is_some());
    }
    assert!(doc.inspect_node(usize::MAX).is_none());

    // 2. Hit-test inspect_node_id_at + inspect_node box model & computed styles
    // #hero starts at (margin=10, margin=10) with outer width = 240 + 24 + 4 = 268
    let hero_id = doc
        .inspect_node_id_at(40.0, 30.0, 0.0)
        .expect("should inspect #hero");
    let hero = doc.inspect_node(hero_id).unwrap();
    assert_eq!(hero.tag, "div");
    assert_eq!(hero.id.as_deref(), Some("hero"));
    assert_eq!(hero.classes, vec!["card".to_owned(), "active".to_owned()]);
    assert_eq!(hero.margin, [10.0, 10.0, 10.0, 10.0]);
    assert_eq!(hero.padding, [12.0, 12.0, 12.0, 12.0]);
    assert_eq!(hero.border, [2.0, 2.0, 2.0, 2.0]);
    assert!((hero.content_rect.width - 240.0).abs() < 0.5);
    assert!((hero.content_rect.height - 40.0).abs() < 0.5);
    assert!((hero.rect.width - 268.0).abs() < 0.5);
    assert!((hero.rect.height - 68.0).abs() < 0.5);
    assert!(hero
        .computed_styles
        .iter()
        .any(|(k, v)| k == "box-shadow" && v.contains("16px")));
    assert!(hero
        .computed_styles
        .iter()
        .any(|(k, v)| k == "background-image" && v.contains("linear-gradient(135deg")));

    // 3. Scroll-aware coordinate inspection inside #scrollbox
    // #scrollbox starts after hero: y = 10 (hero m_top) + 68 (hero h) + 10 (hero m_bot) = 88
    let inner_nid = doc
        .inspect_dom_tree()
        .into_iter()
        .find(|n| n.label.contains("#inner-target"))
        .expect("#inner-target must appear early in DOM snapshot")
        .node_id;
    let before = doc.inspect_node(inner_nid).unwrap();
    assert!(doc.scroll_element_at(40.0, 105.0, 0.0, 80.0));
    let after = doc.inspect_node(inner_nid).unwrap();
    assert!((before.rect.y - after.rect.y - 80.0).abs() < 0.5);
    assert_eq!(
        doc.inspect_node_id_at(40.0, after.rect.y + 10.0, 0.0),
        Some(inner_nid)
    );
}

#[test]
fn bench_scale_100k_diverse_dom_nodes_linear() {
    let mut html = String::with_capacity(4 * 1024 * 1024);
    html.push_str(
        r#"<html><head><title>100K Diverse Benchmark</title><style>
            :root { --accent: #38bdf8; }
            body { margin: 0; padding: 12px; font-size: 14px; }
            .grid { display: grid; grid-template-columns: repeat(4, minmax(180px, 1fr)); gap: 8px; }
            .card {
                width: calc(100% - 4px);
                padding: 6px;
                border: 1px solid #334155;
                border-radius: 6px;
                box-shadow: 0 2px 6px rgba(0,0,0,0.2);
                background: linear-gradient(135deg, #1e293b, #0f172a);
                color: #e2e8f0;
            }
            .card:nth-child(even) .badge { color: var(--accent); font-weight: bold; }
            .flexbar { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 8px; }
            .chip { padding: 4px 8px; border: 1px solid #475569; }
            table { width: 100%; margin-top: 8px; }
            tr:nth-child(odd) td { background: #1e293b; }
            .feed { height: 220px; overflow: auto; }
        </style></head><body><section class="grid">"#,
    );

    // ~28,000 nodes: 3,500 grid cards
    for i in 0..3_500 {
        html.push_str("<div class=\"card\"><h4>Card ");
        html.push_str(&i.to_string());
        html.push_str("</h4><p><span class=\"badge\">태그</span> 내용 <b>#");
        html.push_str(&(i % 97).to_string());
        html.push_str("</b></p></div>");
    }
    html.push_str("</section><section class=\"flexbar\">");

    // ~17,500 nodes: 3,500 flex chips
    for i in 0..3_500 {
        html.push_str("<div class=\"chip\"><span>F");
        html.push_str(&i.to_string());
        html.push_str("</span></div>");
    }
    html.push_str("</section><table>");

    // ~26,000 nodes: 2,400 table rows (with colspan + links)
    for i in 0..2_400 {
        if i % 5 == 0 {
            html.push_str("<tr><td colspan=\"2\"><b>합계</b></td><td>");
            html.push_str(&i.to_string());
            html.push_str("</td><td><a href=\"#r\">보기</a></td></tr>");
        } else {
            html.push_str("<tr><td>A</td><td>B</td><td>C</td><td>D</td></tr>");
        }
    }
    html.push_str("</table><div class=\"feed\">");

    // ~36,000 nodes: inline spans, Korean text, SVGs, and form controls
    for i in 0..6_000 {
        html.push_str("<div><span>항목 ");
        html.push_str(&i.to_string());
        html.push_str(
            "</span><svg width=\"16\" height=\"16\" viewBox=\"0 0 16 16\"><rect x=\"1\" y=\"1\" width=\"14\" height=\"14\" fill=\"#38bdf8\"/></svg><input type=\"checkbox\" checked/></div>",
        );
    }
    html.push_str("</div></body></html>");

    let doc = PageDocument::render_page(&html, "", 1280.0, 800.0);
    assert!(
        doc.dom_node_count() >= 95_000,
        "expected >= 95k DOM nodes, got {}",
        doc.dom_node_count()
    );
    assert!(doc.metrics().layout_boxes > 20_000);
    assert!(doc.metrics().display_commands > 30_000);
    assert!(doc.content_height() > 2_000.0);

    let inspect_tree = doc.inspect_dom_tree();
    assert_eq!(inspect_tree.len(), 500);
    let hit = doc.inspect_node_id_at(40.0, 40.0, 0.0).unwrap();
    assert!(doc.inspect_node(hit).is_some());
}

#[test]
fn rounded_clip_opacity_group_ellipsis_pre_italic_ua_and_fixed() {
    let html = r#"<html><head><style>
        body { margin: 0; font-size: 16px; }
        .hdr { position: fixed; top: 0; left: 0; width: 200px; height: 24px; background: #0f172a; color: #fff; }
        .rclip { width: 160px; height: 40px; overflow: hidden; border: 2px solid #334155; border-radius: 10px; }
        .fade { opacity: 0.45; background: #ef4444; color: #112233; padding: 4px; }
        .fade .child { color: #22c55e; }
        .hidden-op { opacity: 0; background: #000; }
        .ell { width: 110px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
        .prewrap { width: 70px; white-space: pre-wrap; }
        .it { font-style: italic; }
    </style></head><body>
        <div id="hdr" class="hdr">Fixed</div>
        <div class="rclip"><span>Clipped Child</span></div>
        <div class="fade"><p class="child">GroupText</p><span style="opacity: 0.5;">Inl</span></div>
        <div class="hidden-op">GhostText</div>
        <div class="ell">LongASCIIPrefixTruncatedHere</div>
        <div class="ell">안녕하세요매우긴한국어제목텍스트말줄임</div>
        <pre><code>  fn main() {
    println!("ok");
}</code></pre>
        <div class="prewrap">a    b wrapword</div>
        <blockquote id="bq"><em id="em">Em</em> <span id="it" class="it">It</span> <strong>B</strong></blockquote>
        <dl><dt>Key</dt><dd id="dd">Val</dd></dl>
        <figure><figcaption id="fc">Cap</figcaption></figure>
        <table><tr><th id="th">Head</th></tr></table>
        <hr/>
    </body></html>"#;

    let doc = PageDocument::render_page(html, "", 800.0, 600.0);
    let cmds = doc.display_list();

    // 1. PushRoundedClip + balanced PopClip
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::PushRoundedClip { border_radius, .. } if (*border_radius - 8.0).abs() < 0.2
    )));
    let clip_pushes = cmds
        .iter()
        .filter(|c| {
            matches!(
                c,
                DisplayCommand::PushClip { .. } | DisplayCommand::PushRoundedClip { .. }
            )
        })
        .count();
    let clip_pops = cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PopClip))
        .count();
    assert_eq!(clip_pushes, clip_pops);

    // 2. PushOpacity group without double-scaling child RGB alpha; opacity: 0 preserves subtree for real-web reveal containers
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::PushOpacity { opacity } if (*opacity - 0.45).abs() < 0.01
    )));
    let op_pushes = cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PushOpacity { .. }))
        .count();
    let op_pops = cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PopOpacity))
        .count();
    assert_eq!(op_pushes, op_pops);
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, color, .. } if text == "GroupText" && color.a == 255
    )));
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, color, .. } if text == "Inl" && (120..=135).contains(&color.a)
    )));
    assert!(cmds
        .iter()
        .any(|c| matches!(c, DisplayCommand::Text { text, .. } if text == "GhostText")));

    // 3. Ellipsis truncation on ASCII + Korean
    let ell_texts: Vec<&str> = cmds.iter().filter_map(|c| match c {
        DisplayCommand::Text { text, .. } if text.ends_with("...") => Some(text.as_str()),
        _ => None,
    }).collect();
    assert!(ell_texts.iter().any(|t| t.starts_with("Long") && t.len() < 24));
    assert!(ell_texts.iter().any(|t| t.starts_with("안녕") && t.ends_with("...")));

    // 4. <pre> preserves leading indentation & newlines; pre-wrap preserves spaces & wraps
    assert!(cmds.iter().any(|c| matches!(c, DisplayCommand::Text { text, .. } if text.starts_with("  fn main()"))));
    let y_ab = cmds.iter().find_map(|c| match c {
        DisplayCommand::Text { text, rect, .. } if text.starts_with("a    b") => Some(rect.y),
        _ => None,
    }).expect("pre-wrap should preserve 4 consecutive spaces");
    let y_wrap = cmds.iter().find_map(|c| match c {
        DisplayCommand::Text { text, rect, .. } if text.trim() == "wrapword" => Some(rect.y),
        _ => None,
    }).expect("pre-wrap should wrap overflowing word onto next line");
    assert!(y_wrap > y_ab);

    // 5. is_node_fixed, font-style: italic, & UA defaults inspect cleanly
    let hdr_id = doc.dom.find_by_id("hdr").unwrap().0;
    let bq_id = doc.dom.find_by_id("bq").unwrap().0;
    let em_id = doc.dom.find_by_id("em").unwrap().0;
    let it_id = doc.dom.find_by_id("it").unwrap().0;
    let dd_id = doc.dom.find_by_id("dd").unwrap().0;
    let th_id = doc.dom.find_by_id("th").unwrap().0;
    assert!(doc.is_node_fixed(hdr_id));
    assert!(!doc.is_node_fixed(bq_id));
    assert!(!doc.is_node_fixed(usize::MAX));
    for nid in [em_id, it_id] {
        let ins = doc.inspect_node(nid).unwrap();
        assert!(ins.computed_styles.iter().any(|(k, v)| k == "font-style" && v == "italic"));
    }
    assert!((doc.inspect_node(dd_id).unwrap().margin[3] - 32.0).abs() < 0.1);
    assert!(doc.inspect_node(th_id).unwrap().computed_styles.iter().any(|(k, v)| k == "text-align" && v == "center"));
}
