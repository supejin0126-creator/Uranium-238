use super::*;
use crate::engine::css::parse_stylesheet;
use crate::engine::html::parse_html;

#[test]
fn cascade_specificity_and_inheritance() {
    let html = r#"<html><body><div id="app" class="box"><p class="lead">Text</p></div></body></html>"#;
    let css = r#"
        div { color: red; font-size: 20px; }
        #app { color: blue; }
        .box > p.lead { color: #00aa00; font-weight: bold; }
        p { color: yellow; }
    "#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(css);
    let styles = resolve_styles(&dom, &sheet);
    let p = dom.find_first_tag(dom.root, "p").unwrap();
    assert_eq!(styles[p.0].color, Color::rgb(0, 170, 0));
    assert!(styles[p.0].bold);
    assert_eq!(styles[p.0].font_size, 20.0);
}

#[test]
fn hover_does_not_match_statically_but_matches_when_hovered() {
    let html = r#"<div class="wrap"><a href="https://example.com">Link</a></div>"#;
    let css = ".wrap:hover { background-color: #222222; } a { color: #112233; } a:hover { color: #ff0000; }";
    let dom = parse_html(html);
    let sheet = parse_stylesheet(css);
    let a = dom.find_first_tag(dom.root, "a").unwrap();
    let wrap = dom.find_first_tag(dom.root, "div").unwrap();

    let static_styles = resolve_styles(&dom, &sheet);
    assert_eq!(static_styles[a.0].color, Color::rgb(0x11, 0x22, 0x33));
    assert_eq!(static_styles[a.0].cursor, Cursor::Pointer);

    // Hovering <a> matches both a:hover and ancestor .wrap:hover
    let hover_styles = resolve_styles_ex(&dom, &sheet, 1280.0, 800.0, Some(a), None);
    assert_eq!(hover_styles[a.0].color, Color::rgb(0xff, 0x00, 0x00));
    assert_eq!(hover_styles[wrap.0].background_color, Color::rgb(0x22, 0x22, 0x22));
}

#[test]
fn important_em_rem_pseudos_combinators_and_body_bg_propagation() {
    let html = r#"
    <html>
      <style>
        html { font-size: 20px; }
        body { background-color: rgba(10, 20, 30, 0.5); font-size: 1.5em; }
        ul > li:first-child { color: #111111; }
        ul > li:nth-child(even) { color: #222222; }
        li + li:last-child { color: #333333 !important; padding-left: 2rem; }
        a[href^="uranium://"] { text-decoration: line-through; }
      </style>
      <body>
        <ul>
          <li>One</li>
          <li>Two</li>
          <li style="color: #999999;">Three</li>
        </ul>
        <a href="uranium://bench">B</a>
      </body>
    </html>"#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let styles = resolve_styles(&dom, &sheet);

    let html_id = dom.find_first_tag(dom.root, "html").unwrap();
    let body_id = dom.find_first_tag(dom.root, "body").unwrap();
    assert_eq!(
        styles[html_id.0].background_color,
        Color::rgba(10, 20, 30, 128)
    );
    assert_eq!(styles[body_id.0].background_color, Color::rgba(0, 0, 0, 0));
    assert!((styles[body_id.0].font_size - 30.0).abs() < 0.01);

    let ul = dom.find_first_tag(dom.root, "ul").unwrap();
    let lis: Vec<NodeId> = dom
        .children(ul)
        .filter(|&id| dom.node(id).as_element().is_some())
        .collect();
    assert_eq!(styles[lis[0].0].color, Color::rgb(0x11, 0x11, 0x11));
    assert_eq!(styles[lis[1].0].color, Color::rgb(0x22, 0x22, 0x22));
    assert_eq!(styles[lis[2].0].color, Color::rgb(0x33, 0x33, 0x33));
    assert_eq!(styles[lis[2].0].padding_left, Length::Px(40.0));

    let a = dom.find_first_tag(dom.root, "a").unwrap();
    assert_eq!(styles[a.0].text_decoration, TextDecoration::LineThrough);
}

#[test]
fn custom_vars_cascade_inheritance_and_media_queries() {
    let html = r#"
    <html>
      <style>
        :root { --accent: #2563eb; --pad: 12px; }
        .card { background-color: var(--accent); padding: var(--pad) 20px; border: 1px solid var(--missing, #cbd5e1); }
        .card .inner { color: var(--accent); }
        @media (max-width: 600px) { .card { --accent: #dc2626; } }
      </style>
      <body>
        <div class="card"><span class="inner">Hi</span></div>
      </body>
    </html>"#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let card = dom.find_first_tag(dom.root, "div").unwrap();
    let inner = dom.find_first_tag(dom.root, "span").unwrap();

    let wide = resolve_styles_ex(&dom, &sheet, 1280.0, 800.0, None, None);
    assert_eq!(wide[card.0].background_color, Color::rgb(0x25, 0x63, 0xeb));
    assert_eq!(wide[card.0].padding_top, Length::Px(12.0));
    assert_eq!(wide[card.0].padding_left, Length::Px(20.0));
    assert_eq!(wide[card.0].border_color, Color::rgb(0xcb, 0xd5, 0xe1));
    assert_eq!(wide[inner.0].color, Color::rgb(0x25, 0x63, 0xeb));

    let narrow = resolve_styles_ex(&dom, &sheet, 480.0, 800.0, None, None);
    assert_eq!(narrow[card.0].background_color, Color::rgb(0xdc, 0x26, 0x26));
    assert_eq!(narrow[inner.0].color, Color::rgb(0xdc, 0x26, 0x26));
}

#[test]
fn checked_pseudo_calc_em_rem_and_body_gradient_propagation() {
    let html = r#"
    <html>
      <style>
        html { font-size: 20px; }
        body { font-size: 10px; background: linear-gradient(90deg, #112233, #445566); color: #abcdef; }
        .calc { width: calc(2em + 1rem - 10% + 5vw); box-shadow: 0 4px 8px; }
        input { border-color: #64748b; }
        input:checked { border-color: #10b981; }
      </style>
      <body>
        <div class="calc">Box</div>
        <input id="c1" type="checkbox" checked />
        <input id="c2" type="checkbox" />
      </body>
    </html>"#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let styles = resolve_styles_ex(&dom, &sheet, 1000.0, 800.0, None, None);

    let html_id = dom.find_first_tag(dom.root, "html").unwrap();
    let body_id = dom.find_first_tag(dom.root, "body").unwrap();
    assert!(styles[html_id.0].background_image.is_some());
    assert!(styles[body_id.0].background_image.is_none());

    let calc_id = dom.find_first_tag(dom.root, "div").unwrap();
    // 2em(20px) + 1rem(20px) + 5vw(50px) = 90px; percent = -10%
    assert_eq!(
        styles[calc_id.0].width,
        LengthOrAuto::Length(Length::calc(crate::engine::css::CalcLength {
            px: 90.0,
            percent: -10.0,
            ..crate::engine::css::CalcLength::zero()
        }))
    );
    assert!(styles[calc_id.0]
        .box_shadow
        .as_ref()
        .is_some_and(|sh| sh.color.is_none()));

    let c1 = dom.find_by_id("c1").unwrap();
    let c2 = dom.find_by_id("c2").unwrap();
    assert_eq!(styles[c1.0].border_color, Color::rgb(0x10, 0xb9, 0x81));
    assert_ne!(styles[c2.0].border_color, Color::rgb(0x10, 0xb9, 0x81));

    // Toggle checked state dynamically via resolve_styles_with_state
    let mut checked = HashSet::new();
    checked.insert(c2);
    let flipped = resolve_styles_with_state(&dom, &sheet, 1000.0, 800.0, None, None, &checked);
    assert_ne!(flipped[c1.0].border_color, Color::rgb(0x10, 0xb9, 0x81));
    assert_eq!(flipped[c2.0].border_color, Color::rgb(0x10, 0xb9, 0x81));
}

#[test]
fn style_share_cache_matches_uncached_including_nth_child_and_attrs() {
    let mut html = String::from(
        r#"<html><head><style>
            :root { --c: #38bdf8; }
            .row { padding: 4px; color: var(--c); }
            .row:nth-child(even) { background-color: #111827; }
            .badge { color: #10b981; }
            a:link { color: #60a5fa; }
            span[data-hot="1"] { color: #ef4444; }
        </style></head><body><div class="wrap">"#,
    );
    for i in 0..40 {
        let hot = if i % 5 == 0 { r#" data-hot="1""# } else { "" };
        html.push_str(&format!(
            r#"<div class="row"><span class="badge">X</span><span{hot}>Y</span><a href="uranium://a">L</a><a>N</a></div>"#
        ));
    }
    html.push_str("</div></body></html>");
    let dom = parse_html(&html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let checked = HashSet::new();
    let seq = resolve_styles_sequential(&dom, &sheet, 1280.0, 800.0, None, None, &checked);

    // Compare against uncached direct node resolution by verifying exact nth-child, attr, and link semantics.
    let mut row_idx = 0usize;
    for (nid, style) in seq.iter().enumerate() {
        let node = dom.node(NodeId(nid));
        if let Some(el) = node.as_element() {
            if el.tag == "div" && el.has_class("row") {
                row_idx += 1;
                let expected_bg = if row_idx.is_multiple_of(2) {
                    Color::rgb(0x11, 0x18, 0x27)
                } else {
                    Color::rgba(0, 0, 0, 0)
                };
                assert_eq!(style.background_color, expected_bg);
            } else if el.tag == "span" && el.attr("data-hot") == Some("1") {
                assert_eq!(style.color, Color::rgb(0xef, 0x44, 0x44));
            } else if el.tag == "span" && !el.has_class("badge") {
                assert_eq!(style.color, Color::rgb(0x38, 0xbd, 0xf8));
            } else if el.tag == "a" && el.attr("href").is_some() {
                assert_eq!(style.color, Color::rgb(0x60, 0xa5, 0xfa));
            } else if el.tag == "a" && el.attr("href").is_none() {
                assert_ne!(style.color, Color::rgb(0x60, 0xa5, 0xfa));
            }
        }
    }
}
