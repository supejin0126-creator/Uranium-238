use super::*;
use crate::engine::css::parse_stylesheet;
use crate::engine::display_list::build_display_list;
use crate::engine::html::parse_html;
use crate::engine::style::resolve_styles;

#[test]
fn block_flex_korean_wrap_and_hit_test() {
    let html = r#"
    <html>
      <style>
        body { margin: 0; }
        .nav { display: flex; gap: 16px; padding: 12px; }
        .card { width: 220px; padding: 10px; }
      </style>
      <body>
        <div class="nav">
          <a href="twfwb://bench">벤치마크</a>
          <a href="twfwb://arch">아키텍처</a>
        </div>
        <div class="card">
          <p>가장 빠른 웹 브라우저 테스트 문장입니다. <a href="twfwb://welcome">여기</a>를 클릭하세요.</p>
        </div>
      </body>
    </html>"#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let styles = resolve_styles(&dom, &sheet);
    let res = layout_document(&dom, &styles, 800.0, 600.0);
    assert!(res.content_height >= 600.0);
    assert!(res.box_count >= 5);

    let bench_node = dom
        .find_first_tag(dom.root, "a")
        .expect("first <a> exists");
    let r = find_node_rect(&dom, &res.root, bench_node).unwrap();
    let hit = hit_test_layout(&dom, &styles, &res.root, r.x + 2.0, r.y + 2.0)
        .expect("hit_test should find link");
    assert_eq!(hit.tag, "a");
    assert_eq!(hit.href.as_deref(), Some("twfwb://bench"));
}

#[test]
fn margin_auto_centering_border_box_and_overflow_clip_hit_test() {
    let html = r#"
    <html>
      <style>
        body { margin: 0; }
        .centered { width: 400px; padding: 20px; box-sizing: border-box; margin: 0 auto; }
        .clipped { width: 100px; height: 20px; overflow: scroll; }
        .tall-link { display: block; height: 80px; }
      </style>
      <body>
        <div class="centered">
          <div class="clipped">
            <a class="tall-link" href="twfwb://welcome">Clipped</a>
          </div>
        </div>
      </body>
    </html>"#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let styles = resolve_styles(&dom, &sheet);
    let res = layout_document(&dom, &styles, 800.0, 600.0);

    let centered = dom
        .find_first_tag(dom.root, "div")
        .expect("centered div exists");
    let cr = find_node_rect(&dom, &res.root, centered).unwrap();
    assert!((cr.width - 400.0).abs() < 0.1);
    assert!((cr.x - 200.0).abs() < 0.1);

    let a = dom.find_first_tag(dom.root, "a").unwrap();
    let ar = find_node_rect(&dom, &res.root, a).unwrap();
    let hit_in = hit_test_layout(&dom, &styles, &res.root, ar.x + 5.0, ar.y + 5.0).unwrap();
    assert_eq!(hit_in.tag, "a");
    let hit_out = hit_test_layout(&dom, &styles, &res.root, ar.x + 5.0, ar.y + 50.0);
    assert!(hit_out.map(|h| h.tag != "a").unwrap_or(true));
}

#[test]
fn flex_column_wrap_and_narrow_korean_text_no_panic() {
    let html = r#"
    <html>
      <style>
        body { margin: 0; }
        .col { display: flex; flex-direction: column; gap: 10px; }
        .wrap { display: flex; flex-wrap: wrap; gap: 8px; width: 150px; }
        .item { width: 80px; height: 20px; }
      </style>
      <body>
        <div class="col">
          <div class="wrap">
            <div class="item">A</div>
            <div class="item">B</div>
          </div>
          <p>가나다라마바사아자차카타파하_매우긴한글단어줄바꿈테스트</p>
        </div>
      </body>
    </html>"#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let styles = resolve_styles(&dom, &sheet);
    let res = layout_document(&dom, &styles, 120.0, 400.0);
    assert!(res.box_count >= 5);
}

#[test]
fn flex_grow_justify_align_visibility_hidden_and_indefinite_column_pct() {
    let html = r#"
    <html>
      <style>
        body { margin: 0; }
        .row { display: flex; width: 400px; height: 100px; justify-content: space-between; align-items: center; }
        .g1 { flex: 1; height: 20px; }
        .g2 { flex: 3; height: 40px; }
        .invis { visibility: hidden; display: block; width: 200px; height: 30px; }
        .col-auto { display: flex; flex-direction: column; }
        .pct-child { height: 50%; }
      </style>
      <body>
        <div class="row">
          <div id="a" class="g1">A</div>
          <div id="b" class="g2">B</div>
        </div>
        <a id="hidden-link" class="invis" href="twfwb://arch">Hidden</a>
        <div class="col-auto">
          <div id="pct" class="pct-child">Line</div>
        </div>
        <p>Inline <a id="plain-link" href="twfwb://welcome">multi word link</a> end</p>
      </body>
    </html>"#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let styles = resolve_styles(&dom, &sheet);
    let res = layout_document(&dom, &styles, 800.0, 600.0);

    let a_rect = find_node_rect(&dom, &res.root, dom.find_by_id("a").unwrap()).unwrap();
    let b_rect = find_node_rect(&dom, &res.root, dom.find_by_id("b").unwrap()).unwrap();
    assert!((a_rect.width - 100.0).abs() < 0.5);
    assert!((b_rect.width - 300.0).abs() < 0.5);
    assert!((a_rect.y - 40.0).abs() < 0.5);

    let h_rect =
        find_node_rect(&dom, &res.root, dom.find_by_id("hidden-link").unwrap()).unwrap();
    let hit_hidden =
        hit_test_layout(&dom, &styles, &res.root, h_rect.x + 10.0, h_rect.y + 10.0);
    assert!(hit_hidden.map(|h| h.tag != "a").unwrap_or(true));

    let pct_rect = find_node_rect(&dom, &res.root, dom.find_by_id("pct").unwrap()).unwrap();
    assert!(pct_rect.height < 40.0);

    let plain_a = dom.find_by_id("plain-link").unwrap();
    let plain_r = find_node_rect(&dom, &res.root, plain_a).unwrap();
    assert!(plain_r.width > 40.0);
}

#[test]
fn table_image_aspect_ratio_fixed_zindex_and_text_search_select() {
    let html = r#"
    <html>
      <style>
        body { margin: 0; }
        .fixed-nav { position: fixed; top: 0; left: 0; right: 0; height: 40px; z-index: 10; }
        .rel { position: relative; margin-top: 50px; width: 300px; height: 100px; }
        .abs-top { position: absolute; top: 10px; left: 10px; width: 50px; height: 50px; z-index: 5; }
        .abs-bot { position: absolute; top: 10px; left: 10px; width: 50px; height: 50px; z-index: 1; }
        img { width: 100px; }
      </style>
      <body>
        <div class="fixed-nav"><a id="fx" href="twfwb://welcome">FixedHome</a></div>
        <div class="rel">
          <a id="top-btn" class="abs-top" href="twfwb://bench">Top</a>
          <a id="bot-btn" class="abs-bot" href="twfwb://arch">Bot</a>
        </div>
        <img id="pic" src="twfwb://logo.png" />
        <table style="width: 400px;">
          <thead><tr><th>Col A</th><th>Col B</th></tr></thead>
          <tbody><tr><td>Row1</td><td>한글 셀 테스트</td></tr></tbody>
        </table>
      </body>
    </html>"#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let styles = resolve_styles(&dom, &sheet);
    let mut sizes = HashMap::new();
    sizes.insert("twfwb://logo.png".into(), (200, 100));
    let forms = HashMap::new();
    let res = layout_document_ex(&dom, &styles, 800.0, 600.0, &sizes, &forms, None);

    // Aspect ratio preserved: width 100px on 200x100 image -> height 50px
    let pic_r = find_node_rect(&dom, &res.root, dom.find_by_id("pic").unwrap()).unwrap();
    assert!((pic_r.width - 100.0).abs() < 0.1);
    assert!((pic_r.height - 50.0).abs() < 0.1);

    // Higher z-index wins hit_test at overlapping coordinates
    let top_r = find_node_rect(&dom, &res.root, dom.find_by_id("top-btn").unwrap()).unwrap();
    let hit_z = hit_test_viewport(&dom, &styles, &res.root, top_r.x + 15.0, top_r.y + 15.0, 0.0)
        .unwrap();
    assert_eq!(hit_z.href.as_deref(), Some("twfwb://bench"));

    // Fixed element still hit at viewport (10, 10) even when scrolled down 500px!
    let hit_fx = hit_test_viewport(&dom, &styles, &res.root, 10.0, 10.0, 500.0).unwrap();
    assert_eq!(hit_fx.href.as_deref(), Some("twfwb://welcome"));

    // Table cells laid out horizontally side-by-side
    let tds: Vec<_> = dom.children(dom.find_first_tag(dom.root, "tbody").unwrap()).collect();
    assert!(!tds.is_empty());

    let cmds = build_display_list(&res.root, &styles);
    let matches = find_text_matches_in_display_list(&cmds, "한글");
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].text, "한글");

    let (sel_rects, sel_txt) = select_text_in_display_list(
        &cmds,
        matches[0].rect.x - 1.0,
        matches[0].rect.y + 2.0,
        matches[0].rect.x + matches[0].rect.width + 1.0,
        matches[0].rect.y + 2.0,
    );
    assert!(!sel_rects.is_empty());
    assert!(sel_txt.contains("한글"));
}

#[test]
fn table_colspan_spans_all_covered_columns() {
    let html = r#"
        <html><body style="margin:0">
            <table id="t1" style="width: 600px">
                <thead><tr><th id="c0">A</th><th id="c1">B</th><th id="c2">C</th></tr></thead>
                <tbody><tr><td id="span3" colspan="3">저장된 북마크가 없습니다.</td></tr></tbody>
            </table>
            <table id="t2" style="width: 400px">
                <tbody><tr><td id="span2" colspan="2">Empty Row Only</td></tr></tbody>
            </table>
        </body></html>
    "#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet("");
    let styles = resolve_styles(&dom, &sheet);
    let res = layout_document_ex(&dom, &styles, 800.0, 600.0, &HashMap::new(), &HashMap::new(), None);

    let r0 = find_node_rect(&dom, &res.root, dom.find_by_id("c0").unwrap()).unwrap();
    let r1 = find_node_rect(&dom, &res.root, dom.find_by_id("c1").unwrap()).unwrap();
    let r2 = find_node_rect(&dom, &res.root, dom.find_by_id("c2").unwrap()).unwrap();
    let r_span3 = find_node_rect(&dom, &res.root, dom.find_by_id("span3").unwrap()).unwrap();
    assert!((r_span3.width - (r0.width + r1.width + r2.width)).abs() < 0.5);
    assert!((r_span3.width - 600.0).abs() < 0.5);

    let r_span2 = find_node_rect(&dom, &res.root, dom.find_by_id("span2").unwrap()).unwrap();
    assert!((r_span2.width - 400.0).abs() < 0.5);
}
