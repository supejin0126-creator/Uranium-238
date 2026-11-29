use uranium_238::engine::css::parse_stylesheet;
use uranium_238::engine::display_list::build_display_list;
use uranium_238::engine::html::parse_html;
use uranium_238::engine::layout::{find_node_rect, layout_document, LayoutBox, LayoutResult};
use uranium_238::engine::style::resolve_styles;
use uranium_238::engine::{DisplayCommand, Rect};

fn render(html: &str, vw: f32, vh: f32) -> (uranium_238::engine::dom::DomTree, LayoutResult, Vec<DisplayCommand>) {
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let styles = resolve_styles(&dom, &sheet);
    let layout = layout_document(&dom, &styles, vw, vh);
    let cmds = build_display_list(&layout.root, &styles);
    (dom, layout, cmds)
}

fn rect_of(dom: &uranium_238::engine::dom::DomTree, root: &LayoutBox, id: &str) -> Rect {
    let nid = dom.find_by_id(id).unwrap_or_else(|| panic!("missing #{id}"));
    find_node_rect(dom, root, nid).unwrap_or_else(|| panic!("missing rect for #{id}"))
}

fn text_cmds(cmds: &[DisplayCommand]) -> Vec<(&str, Rect)> {
    cmds.iter()
        .filter_map(|c| match c {
            DisplayCommand::Text { text, rect, .. } => Some((text.as_str(), *rect)),
            _ => None,
        })
        .collect()
}

#[test]
fn no_one_char_vertical_wrapping_in_flex_inline_block_and_float() {
    let html = r#"<!DOCTYPE html><html><style>
        body { margin: 0; font-size: 16px; }
        .nav { display: flex; width: 900px; gap: 8px; align-items: center; }
        .nav-item { display: block; padding: 6px 14px; border: 1px solid #ccc; }
        .col-meta { display: flex; flex-direction: column; padding: 4px 8px; }
        .search { width: 100%; padding: 6px 10px; }
        .ib { display: inline-block; padding: 4px 12px; border: 2px solid #999; }
        .fl { float: left; padding: 4px 12px; border: 1px solid #999; }
    </style><body>
        <nav class="nav">
          <a id="store" class="nav-item">스토어</a>
          <a id="namu" class="nav-item">나무위키</a>
          <a id="act" class="nav-item">Actions</a>
          <div id="colbox" class="col-meta"><span>메뉴</span></div>
          <div id="srch" class="search">Search</div>
        </nav>
        <div><span id="ib-store" class="ib">스토어</span><span id="ib-namu" class="ib">나무위키</span></div>
        <div style="overflow: hidden;"><div id="fl-namu" class="fl">나무위키</div></div>
    </body></html>"#;
    let (dom, layout, cmds) = render(html, 1280.0, 800.0);
    let texts = text_cmds(&cmds);

    for label in ["스토어", "나무위키", "Actions"] {
        assert!(
            texts.iter().any(|(t, _)| t.contains(label)),
            "expected unbroken '{label}', got: {:?}",
            texts.iter().map(|(t, _)| *t).collect::<Vec<_>>()
        );
    }
    for id in ["store", "namu", "act", "ib-store", "ib-namu", "fl-namu"] {
        let r = rect_of(&dom, &layout.root, id);
        assert!(r.height < 44.0, "#{id} wrapped unexpectedly: {r:?}");
        assert!(r.width > 50.0, "#{id} width starved of padding+text: {r:?}");
    }
    let col_r = rect_of(&dom, &layout.root, "colbox");
    assert!(col_r.width < 120.0, "column-flex inside row-flex must shrink-to-fit: {col_r:?}");
}

#[test]
fn inline_preserves_pending_space_between_text_and_inline_box() {
    let html = r#"<!DOCTYPE html><html><style>
        body { margin: 0; font-size: 16px; }
        .pill { display: inline-block; padding: 0 6px; }
    </style><body>
        <p><span>Click </span><span id="pill1" class="pill">Go</span><span> now</span></p>
        <p><span>Alpha</span> <span id="pill2" class="pill">Mid</span> <span>Omega</span></p>
    </body></html>"#;
    let (dom, layout, cmds) = render(html, 800.0, 600.0);
    let texts = text_cmds(&cmds);

    // Adjacent spans carrying spaces: trailing space kept before pill1 and leading space kept in " now"
    assert!(texts.iter().any(|(t, _)| *t == "Click "), "missing trailing space in 'Click ': {texts:?}");
    assert!(texts.iter().any(|(t, _)| *t == " now"), "missing leading space in ' now': {texts:?}");

    // Separate text-node spaces between spans and inline-block: Omega must start after pill2 + space
    let alpha_r = texts.iter().find(|(t, _)| *t == "Alpha").unwrap().1;
    let pill2_r = rect_of(&dom, &layout.root, "pill2");
    let omega_r = texts.iter().find(|(t, _)| *t == "Omega").unwrap().1;
    assert!(pill2_r.x > alpha_r.x + alpha_r.width + 2.0, "space before pill2 dropped: {alpha_r:?} {pill2_r:?}");
    assert!(omega_r.x > pill2_r.x + pill2_r.width + 2.0, "space after pill2 dropped: {pill2_r:?} {omega_r:?}");
}

#[test]
fn position_absolute_and_fixed_static_and_bottom_placement() {
    let html = r#"<!DOCTYPE html><html><style>
        body { margin: 0; font-size: 16px; }
        .rel-card { position: relative; width: 400px; }
        .flex-col { display: flex; flex-direction: column; position: relative; width: 400px; }
        .grid-wrap { display: grid; grid-template-columns: 1fr; position: relative; width: 400px; }
        .abs-auto { position: absolute; width: 120px; height: 30px; }
        .abs-bot { position: absolute; bottom: 0; left: 0; width: 100%; height: 40px; }
        .fix-bot { position: fixed; bottom: 0; left: 0; width: 100%; height: 48px; }
    </style><body>
        <div class="rel-card">
          <div style="height: 200px;">HeaderBlock</div>
          <div id="blk-abs" class="abs-auto">BlockStatic</div>
          <div id="rel-footer" class="abs-bot">RelFooter</div>
        </div>
        <div style="position: relative; width: 400px;">
          <span>Trigger</span><div id="drop-abs" class="abs-auto">Dropdown</div>
        </div>
        <div style="position: relative; width: 400px;">
          <p style="margin:0;">Hello <span id="badge-abs" style="position:absolute;">NEW</span></p>
        </div>
        <div class="flex-col">
          <div style="height: 120px;">FlexTop</div>
          <div id="flex-abs" class="abs-auto">FlexStatic</div>
        </div>
        <div class="grid-wrap">
          <div style="height: 100px;">GridRow1</div>
          <div id="grid-abs" class="abs-auto">GridStatic</div>
        </div>
        <footer id="vp-abs-footer" style="position: absolute; bottom: 0; left: 0; width: 100%; height: 50px;">VpFooter</footer>
        <footer id="vp-fix-footer" class="fix-bot">FixedFooter</footer>
    </body></html>"#;
    let (dom, layout, _) = render(html, 1280.0, 800.0);

    let blk_abs = rect_of(&dom, &layout.root, "blk-abs");
    assert!((blk_abs.y - 200.0).abs() < 1.0, "block abs static_y expected ~200: {blk_abs:?}");

    let rel_ft = rect_of(&dom, &layout.root, "rel-footer");
    assert!((rel_ft.y - 160.0).abs() < 1.0, "rel-footer bottom:0 expected ~160: {rel_ft:?}");

    let drop_abs = rect_of(&dom, &layout.root, "drop-abs");
    assert!(drop_abs.y >= 218.0, "inline block-abs dropdown must sit below Trigger: {drop_abs:?}");

    let badge_abs = rect_of(&dom, &layout.root, "badge-abs");
    assert!(badge_abs.x > 25.0, "inline abs badge must keep static_x after 'Hello ': {badge_abs:?}");

    let flex_abs = rect_of(&dom, &layout.root, "flex-abs");
    let grid_abs = rect_of(&dom, &layout.root, "grid-abs");
    assert!(flex_abs.y > drop_abs.y + 100.0, "flex-col abs static_y expected below FlexTop: {flex_abs:?}");
    assert!(grid_abs.y > flex_abs.y + 80.0, "grid abs static_y expected below GridRow1: {grid_abs:?}");

    let vp_abs = rect_of(&dom, &layout.root, "vp-abs-footer");
    let vp_fix = rect_of(&dom, &layout.root, "vp-fix-footer");
    assert!((vp_abs.y - 750.0).abs() < 1.0, "vp-abs-footer bottom:0 expected 750: {vp_abs:?}");
    assert!((vp_fix.y - 752.0).abs() < 1.0, "vp-fix-footer bottom:0 expected 752: {vp_fix:?}");
}

#[test]
fn hidden_opacity_visibility_sr_only_and_collapsed_overflow_do_not_leak() {
    let html = r#"<!DOCTYPE html><html><style>
        body { margin: 0; font-size: 16px; }
        .op0 { opacity: 0; }
        .vis-h { visibility: hidden; background: #ef4444; padding: 8px; }
        .vis-v { visibility: visible; }
        .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; padding: 0; border: 0; }
        .collapsed-mh { max-height: 0; overflow: hidden; padding: 12px; }
        .collapsed-h0 { height: 0; overflow: hidden; }
        .collapsed-w0 { width: 0; overflow: hidden; }
    </style><body>
        <div>VisibleMain</div>
        <div class="op0">
          <span>LeakOpacityBlock</span>
          <div style="position: fixed; top: 0; left: 0;">LeakOpacityFixed</div>
        </div>
        <p><span style="opacity: 0;">LeakOpacityInline</span></p>
        <div class="vis-h">LeakVisHiddenOnly</div>
        <div class="vis-h"><span>LeakVisParent</span><span class="vis-v">ShownVisChild</span></div>
        <span class="sr-only">LeakSrOnlyText</span>
        <div id="mh0" class="collapsed-mh"><p>LeakCollapsedMaxHeight</p></div>
        <div class="collapsed-h0"><p>LeakCollapsedHeight0</p></div>
        <div class="collapsed-w0"><p>LeakCollapsedWidth0</p></div>
    </body></html>"#;
    let (dom, layout, cmds) = render(html, 1280.0, 800.0);
    let texts: Vec<&str> = text_cmds(&cmds).into_iter().map(|(t, _)| t).collect();

    assert!(texts.iter().any(|t| t.contains("VisibleMain")));
    assert!(texts.iter().any(|t| t.contains("ShownVisChild")), "vis:visible child must paint: {texts:?}");
    // Real-web safeguard: normal opacity:0 and collapsed height:0/max-height:0 containers must not drop body text
    assert!(texts.iter().any(|t| t.contains("LeakOpacityBlock")), "opacity:0 container must not skip subtree: {texts:?}");
    assert!(texts.iter().any(|t| t.contains("LeakCollapsedHeight0")), "height:0 overflow:hidden container must not clip away children: {texts:?}");
    for forbidden in ["LeakVisHiddenOnly", "LeakVisParent", "LeakSrOnlyText"] {
        assert!(!texts.iter().any(|t| t.contains(forbidden)), "'{forbidden}' leaked: {texts:?}");
    }
    let mh0 = rect_of(&dom, &layout.root, "mh0");
    assert!(mh0.height <= 0.5, "max-height:0 overflow:hidden must clamp height to 0: {mh0:?}");
    assert!(
        !cmds.iter().any(|c| matches!(
            c, DisplayCommand::SolidRect { color, .. } if color.r == 0xef && color.g == 0x44 && color.b == 0x44
        )),
        "visibility:hidden parent background must not paint"
    );
}

#[test]
fn multi_column_grid_and_flex_sidebar_main_layouts() {
    let html = r#"<!DOCTYPE html><html><style>
        body { margin: 0; font-size: 16px; }
        .wiki-grid { display: grid; grid-template-columns: auto 1fr 240px; width: 1200px; }
        .mm-grid { display: grid; grid-template-columns: 220px minmax(0, 1fr) 260px; gap: 16px; width: 1200px; }
        .rep3 { display: grid; grid-template-columns: repeat(3, 1fr); width: 900px; }
        .auto-stretch { display: grid; grid-template-columns: 220px auto; width: 1000px; }
        .flex-app { display: flex; width: 1000px; gap: 12px; }
        .flex-side { width: 220px; }
        .flex-main { flex: 1; }
        .flex-right { padding: 0 12px; }
    </style><body>
        <div class="wiki-grid">
          <aside id="w-left" style="width: 180px;">Nav</aside>
          <main id="w-main">Article</main>
          <aside id="w-right">TOC</aside>
        </div>
        <div class="mm-grid">
          <aside id="m-left">Side</aside>
          <main id="m-main">MainPane</main>
          <aside id="m-right">Right</aside>
        </div>
        <div class="rep3"><div id="r1">Card1</div><div id="r2">Card2</div></div>
        <div class="auto-stretch"><div id="a-left">Menu</div><div id="a-main">Body</div></div>
        <div class="flex-app">
          <aside id="f-left" class="flex-side">Sidebar</aside>
          <main id="f-main" class="flex-main">MainContent</main>
          <aside id="f-right" class="flex-right">도구모음</aside>
        </div>
    </body></html>"#;
    let (dom, layout, _) = render(html, 1280.0, 800.0);

    let (wl, wm, wr) = (rect_of(&dom, &layout.root, "w-left"), rect_of(&dom, &layout.root, "w-main"), rect_of(&dom, &layout.root, "w-right"));
    assert!((wl.y - wm.y).abs() < 0.5 && (wm.y - wr.y).abs() < 0.5 && wl.x < wm.x && wm.x < wr.x);
    assert!((wl.width - 180.0).abs() < 1.0 && (wm.width - 780.0).abs() < 1.0 && (wr.width - 240.0).abs() < 1.0);

    let (ml, mm, mr) = (rect_of(&dom, &layout.root, "m-left"), rect_of(&dom, &layout.root, "m-main"), rect_of(&dom, &layout.root, "m-right"));
    assert!((ml.y - mm.y).abs() < 0.5 && (mm.y - mr.y).abs() < 0.5);
    assert!((ml.width - 220.0).abs() < 1.0 && (mm.width - 688.0).abs() < 1.0 && (mr.width - 260.0).abs() < 1.0);

    let (r1, r2) = (rect_of(&dom, &layout.root, "r1"), rect_of(&dom, &layout.root, "r2"));
    assert!((r1.width - 300.0).abs() < 1.0 && (r2.x - 300.0).abs() < 1.0);

    let (al, am) = (rect_of(&dom, &layout.root, "a-left"), rect_of(&dom, &layout.root, "a-main"));
    assert!((al.width - 220.0).abs() < 1.0 && (am.width - 780.0).abs() < 1.0);

    let (fl, fm, fr) = (rect_of(&dom, &layout.root, "f-left"), rect_of(&dom, &layout.root, "f-main"), rect_of(&dom, &layout.root, "f-right"));
    assert!((fl.y - fm.y).abs() < 0.5 && (fm.y - fr.y).abs() < 0.5);
    assert!((fl.width - 220.0).abs() < 1.0 && fm.width > 650.0 && fr.height < 35.0 && fr.x + fr.width <= 1000.5);
}
