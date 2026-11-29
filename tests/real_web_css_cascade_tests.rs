use uranium_238::engine::css::{
    parse_stylesheet, resolve_css_vars, Display, GridTrack, GridTrackBound, Length, LengthOrAuto,
    MediaQuery,
};
use uranium_238::engine::html::parse_html;
use uranium_238::engine::style::{resolve_styles, resolve_styles_ex};
use uranium_238::engine::Color;

#[test]
fn media_queries_types_units_level4_ranges_and_desktop_features() {
    // Print & speech excluded on screen; `not print` / `not speech` true on screen
    assert!(!MediaQuery::parse("@media print").matches(1280.0, 800.0));
    assert!(!MediaQuery::parse("@media speech").matches(1280.0, 800.0));
    assert!(MediaQuery::parse("@media not print").matches(1280.0, 800.0));
    assert!(MediaQuery::parse("@media not speech").matches(1280.0, 800.0));
    assert!(MediaQuery::parse("@media screen and (min-width: 48em)").matches(768.0, 800.0));
    assert!(!MediaQuery::parse("@media screen and (min-width: 48rem)").matches(767.0, 800.0));
    assert!(MediaQuery::parse("@media (max-height: 50rem)").matches(1280.0, 800.0));
    assert!(!MediaQuery::parse("@media (min-height: 801px)").matches(1280.0, 800.0));

    // CSS Media Queries Level 4 range syntax: mobile & desktop strictly mutually exclusive at 768px
    let desktop = MediaQuery::parse("@media (width >= 768px)");
    let mobile = MediaQuery::parse("@media (width < 768px)");
    assert!(desktop.matches(768.0, 800.0) && !mobile.matches(768.0, 800.0));
    assert!(!desktop.matches(767.0, 800.0) && mobile.matches(767.0, 800.0));

    let tablet = MediaQuery::parse("@media (768px <= width <= 1024px)");
    assert!(!tablet.matches(767.0, 800.0));
    assert!(tablet.matches(768.0, 800.0));
    assert!(tablet.matches(1024.0, 800.0));
    assert!(!tablet.matches(1025.0, 800.0));

    let strict_w = MediaQuery::parse("@media (width > 640px) and (width <= 1024px)");
    assert!(!strict_w.matches(640.0, 800.0));
    assert!(strict_w.matches(641.0, 800.0));
    assert!(strict_w.matches(1024.0, 800.0));
    assert!(!strict_w.matches(1025.0, 800.0));

    let h_range = MediaQuery::parse("@media (600px <= height < 900px)");
    assert!(h_range.matches(1280.0, 600.0));
    assert!(h_range.matches(1280.0, 899.0));
    assert!(!h_range.matches(1280.0, 900.0));

    // Desktop vs mobile/accessibility/unknown features
    for true_q in [
        "@media (hover: hover)",
        "@media (any-hover: hover)",
        "@media (pointer: fine)",
        "@media (any-pointer: fine)",
        "@media (prefers-color-scheme: light)",
        "@media (prefers-reduced-motion: no-preference)",
        "@media (forced-colors: none)",
        "@media (prefers-contrast: no-preference)",
        "@media (hover)",
        "@media (pointer)",
        "@media screen and not (max-width: 600px)",
    ] {
        assert!(MediaQuery::parse(true_q).matches(1280.0, 800.0), "{true_q}");
    }
    for false_q in [
        "@media (hover: none)",
        "@media (any-hover: none)",
        "@media (pointer: coarse)",
        "@media (any-pointer: coarse)",
        "@media (prefers-reduced-motion: reduce)",
        "@media (forced-colors: active)",
        "@media (prefers-contrast: more)",
        "@media (prefers-color-scheme: dark)",
        "@media (max-device-width: 768px)",
        "@media (unknown-feature: anything)",
        "@media (unknown-bool-feature)",
    ] {
        assert!(!MediaQuery::parse(false_q).matches(1280.0, 800.0), "{false_q}");
    }
}

#[test]
fn nested_media_inside_layer_supports_and_media_preserves_all_conditions() {
    let html = r#"<html><head><style>
        .box { color: #111111; }
        @layer base {
            @media (width >= 768px) {
                @supports (display: grid) {
                    @media (width <= 1200px) {
                        .box { color: #22aa44; }
                    }
                }
            }
        }
        @media print { .box { color: #ff0000 !important; } }
        @media (width < 768px) { .box { display: none; } }
        @media (width >= 768px) { .box { display: flex; } }
    </style></head><body><div class="box">Hi</div></body></html>"#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let box_id = dom.find_first_tag(dom.root, "div").unwrap();

    // Inside [768, 1200]: nested color applies, display is flex (print rule excluded!)
    let mid = resolve_styles_ex(&dom, &sheet, 1024.0, 800.0, None, None);
    assert_eq!(mid[box_id.0].color, Color::rgb(0x22, 0xaa, 0x44));
    assert_eq!(mid[box_id.0].display, Display::Flex);

    // Above 1200: inner max-width media fails so base color remains, display stays flex
    let wide = resolve_styles_ex(&dom, &sheet, 1280.0, 800.0, None, None);
    assert_eq!(wide[box_id.0].color, Color::rgb(0x11, 0x11, 0x11));
    assert_eq!(wide[box_id.0].display, Display::Flex);

    // Below 768: mobile branch matches exclusively
    let narrow = resolve_styles_ex(&dom, &sheet, 600.0, 800.0, None, None);
    assert_eq!(narrow[box_id.0].color, Color::rgb(0x11, 0x11, 0x11));
    assert_eq!(narrow[box_id.0].display, Display::None);
}

#[test]
fn important_cascade_priority_and_math_override() {
    let html = r#"<html><head><style>
        .d-none { display: none !important; }
        .hidden { display: none ! important; }
        [hidden] { display: none !important; }
        div.menu { display: flex; width: clamp(100px, 50%, 400px); }
        .fixed-w { width: 250px !important; height: 20px; background-color: #123456; }
    </style></head><body>
        <div id="a" class="menu d-none">A</div>
        <div id="b" class="menu hidden" style="display: block;">B</div>
        <div id="c" class="menu" hidden>C</div>
        <div id="d" class="menu d-none" style="display: flex !important;">D</div>
        <div id="e" class="menu fixed-w">E</div>
    </body></html>"#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let styles = resolve_styles(&dom, &sheet);

    assert_eq!(styles[dom.find_by_id("a").unwrap().0].display, Display::None);
    assert_eq!(styles[dom.find_by_id("b").unwrap().0].display, Display::None);
    assert_eq!(styles[dom.find_by_id("c").unwrap().0].display, Display::None);
    assert_eq!(styles[dom.find_by_id("d").unwrap().0].display, Display::Flex);

    let e = dom.find_by_id("e").unwrap();
    assert_eq!(
        styles[e.0].width,
        LengthOrAuto::Length(Length::Px(250.0))
    );
    // End-to-end check: non-important clamp(100px, 50%, 400px) must not shadow !important 250px in layout
    let doc = uranium_238::engine::PageDocument::render_page(html, "", 1280.0, 800.0);
    assert!(doc.display_list().iter().any(|cmd| matches!(
        cmd,
        uranium_238::engine::DisplayCommand::SolidRect { rect, color, .. }
            if *color == Color::rgb(0x12, 0x34, 0x56) && (rect.width - 250.0).abs() < 0.5
    )));
}

#[test]
fn attribute_selectors_and_is_where_not_accuracy() {
    let html = r#"<html><head><style>
        a[data-tag] { padding-top: 1px; }
        a[data-role=primary] { padding-right: 2px; }
        a[data-tokens~="beta"] { padding-bottom: 3px; }
        a[lang|="en"] { padding-left: 4px; }
        a[href^="https://" i] { margin-top: 5px; }
        a[href$=".pdf" i] { margin-right: 6px; }
        a[title*="box]ok" i] { margin-bottom: 7px; }
        a[href^=""] { color: #ff0000; }
        a[data-tokens~=""] { color: #ff0000; }
        :where(.card) { color: #111111; }
        div { color: #222222; }
        :is(.hero, #special) { background-color: #334455; }
        p:not(.muted, [data-skip]) { color: #00aa88; }
    </style></head><body>
        <a id="l1" data-tag data-role="primary" data-tokens="alpha beta gamma" lang="en-US" href="HTTPS://x.test/doc.PDF" title="A [BOX]OK test">L1</a>
        <a id="l2" data-tokens="alphabet" lang="english" href="http://x.test/a.txt" title="nope">L2</a>
        <div id="w" class="card">W</div>
        <div id="h" class="hero">H</div>
        <p id="p1">Shown</p>
        <p id="p2" class="muted">Muted</p>
        <p id="p3" data-skip="1">Skip</p>
    </body></html>"#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let styles = resolve_styles(&dom, &sheet);

    let l1 = &styles[dom.find_by_id("l1").unwrap().0];
    assert_eq!(l1.padding_top, Length::Px(1.0));
    assert_eq!(l1.padding_right, Length::Px(2.0));
    assert_eq!(l1.padding_bottom, Length::Px(3.0));
    assert_eq!(l1.padding_left, Length::Px(4.0));
    assert_eq!(l1.margin_top, LengthOrAuto::Length(Length::Px(5.0)));
    assert_eq!(l1.margin_right, LengthOrAuto::Length(Length::Px(6.0)));
    assert_eq!(l1.margin_bottom, LengthOrAuto::Length(Length::Px(7.0)));
    assert_ne!(l1.color, Color::rgb(0xff, 0, 0));

    let l2 = &styles[dom.find_by_id("l2").unwrap().0];
    assert_eq!(l2.padding_bottom, Length::Px(0.0));
    assert_eq!(l2.padding_left, Length::Px(0.0));
    assert_eq!(l2.margin_top, LengthOrAuto::Length(Length::Px(0.0)));

    // :where(.card) has 0 specificity, so `div` (0,0,1) beats it
    assert_eq!(styles[dom.find_by_id("w").unwrap().0].color, Color::rgb(0x22, 0x22, 0x22));
    assert_eq!(
        styles[dom.find_by_id("h").unwrap().0].background_color,
        Color::rgb(0x33, 0x44, 0x55)
    );
    assert_eq!(styles[dom.find_by_id("p1").unwrap().0].color, Color::rgb(0, 0xaa, 0x88));
    assert_ne!(styles[dom.find_by_id("p2").unwrap().0].color, Color::rgb(0, 0xaa, 0x88));
    assert_ne!(styles[dom.find_by_id("p3").unwrap().0].color, Color::rgb(0, 0xaa, 0x88));
}

#[test]
fn unsupported_pseudos_fail_entire_selector_never_stripping_to_prefix() {
    let html = r#"<html><head><style>
        div { color: #102030; }
        div::before { color: #ff0000 !important; display: none !important; }
        div::after { color: #ff0000 !important; }
        div:before { color: #ff0000 !important; }
        div:after { color: #ff0000 !important; }
        div:focus-within { color: #ff0000 !important; }
        div:has(> span) { color: #ff0000 !important; }
        div:target { color: #ff0000 !important; }
        div:unknown-fn(a, b) { color: #ff0000 !important; }
        div:not(:has(span)) { color: #ff0000 !important; }
        div:not(:focus-within) { color: #ff0000 !important; }
        div:not(::before) { color: #ff0000 !important; }
        div:not() { color: #ff0000 !important; }
        div > { color: #ff0000 !important; }
        div[bad==1] { color: #ff0000 !important; }
        .ok::before, .keep { background-color: #11aa22; }
        :is(.bad::before, .keep) { padding-left: 9px; }
    </style></head><body>
        <div id="t" class="ok"><span>Inner</span></div>
        <div id="k" class="keep">Keep</div>
    </body></html>"#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let styles = resolve_styles(&dom, &sheet);

    let t = &styles[dom.find_by_id("t").unwrap().0];
    assert_eq!(t.color, Color::rgb(0x10, 0x20, 0x30));
    assert_eq!(t.display, Display::Block);
    assert_eq!(t.background_color, Color::rgba(0, 0, 0, 0));

    // Valid sibling selector in comma list & :is() still matches while dropping only unsupported branches
    let k = &styles[dom.find_by_id("k").unwrap().0];
    assert_eq!(k.background_color, Color::rgb(0x11, 0xaa, 0x22));
    assert_eq!(k.padding_left, Length::Px(9.0));
    let parsed_list = uranium_238::engine::css::parse_selector_list(".ok::before, .keep, #x:focus-within");
    assert_eq!(parsed_list.len(), 1);
}

#[test]
fn style_share_cache_soundness_with_ancestor_attrs_and_important() {
    let html = r#"<html><head><style>
        section[data-active="1"] > div { color: #ee2222; }
        .item { display: block; color: #112233; }
        .off { display: none !important; }
    </style></head><body>
        <section data-active="1"><div id="hot" class="item">Hot</div></section>
        <section><div id="cold" class="item">Cold</div></section>
        <section><div id="hid" class="item off">Off</div></section>
    </body></html>"#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let styles = resolve_styles(&dom, &sheet);

    assert_eq!(styles[dom.find_by_id("hot").unwrap().0].color, Color::rgb(0xee, 0x22, 0x22));
    assert_eq!(styles[dom.find_by_id("cold").unwrap().0].color, Color::rgb(0x11, 0x22, 0x33));
    assert_eq!(styles[dom.find_by_id("hid").unwrap().0].display, Display::None);
}

#[test]
fn nested_vars_multivar_shorthands_cycles_and_grid_template_columns() {
    let mut vars = std::collections::HashMap::new();
    vars.insert("--broken".into(), "var(--missing)".into());
    vars.insert("--cyc1".into(), "var(--cyc2)".into());
    vars.insert("--cyc2".into(), "var(--cyc1)".into());
    vars.insert("--init".into(), "initial".into());

    assert_eq!(resolve_css_vars("var(--a, var(--b, #abcdef))", &vars).as_deref(), Some("#abcdef"));
    assert_eq!(resolve_css_vars("var(--broken, #123456)", &vars).as_deref(), Some("#123456"));
    assert_eq!(resolve_css_vars("var(--init, 24px)", &vars).as_deref(), Some("24px"));
    assert_eq!(resolve_css_vars("var(--cyc1)", &vars), None);
    assert_eq!(resolve_css_vars("var(--cyc1, #654321)", &vars).as_deref(), Some("#654321"));

    let html = r#"<html><head><style>
        :root {
            --c-fallback: #1d4ed8;
            --bg-main: #0f172a;
            --bw: 2px;
            --bc: #22c55e;
            --w: 320px;
            --py: 8px;
            --px: 16px;
            --rg: 10px;
            --cg: 14px;
            --disp: grid;
        }
        #g1 {
            display: var(--missing-d, var(--disp, flex));
            color: var(--missing-c, var(--c-fallback, #000));
            background: var(--missing-bg, var(--bg-main));
            border: var(--bw) solid var(--missing-bc, var(--bc));
            width: var(--missing-w, var(--w));
            padding: var(--py) var(--px);
            gap: var(--rg) var(--cg);
            grid-template-columns: auto 1fr 240px;
        }
        #g2 {
            display: grid;
            grid-template-columns: repeat(3, minmax(0, 1fr));
        }
        #g3 {
            display: grid;
            grid-template-columns: [nav] 220px [main-start] minmax(0, 1fr) [main-end] fit-content(260px);
        }
    </style></head><body><div id="g1">1</div><div id="g2">2</div><div id="g3">3</div></body></html>"#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let styles = resolve_styles(&dom, &sheet);

    let g1 = &styles[dom.find_by_id("g1").unwrap().0];
    assert_eq!(g1.display, Display::Grid);
    assert_eq!(g1.color, Color::rgb(0x1d, 0x4e, 0xd8));
    assert_eq!(g1.background_color, Color::rgb(0x0f, 0x17, 0x2a));
    assert_eq!(g1.border_top_width, Length::Px(2.0));
    assert_eq!(g1.border_color, Color::rgb(0x22, 0xc5, 0x5e));
    assert_eq!(g1.width, LengthOrAuto::Length(Length::Px(320.0)));
    assert_eq!(g1.padding_top, Length::Px(8.0));
    assert_eq!(g1.padding_left, Length::Px(16.0));
    assert_eq!(g1.row_gap, Length::Px(10.0));
    assert_eq!(g1.column_gap, Length::Px(14.0));
    assert_eq!(
        g1.grid_template_columns.as_deref().unwrap().tracks,
        vec![GridTrack::Auto, GridTrack::Fr(1.0), GridTrack::Length(Length::Px(240.0))]
    );

    let g2 = &styles[dom.find_by_id("g2").unwrap().0];
    assert_eq!(
        g2.grid_template_columns.as_deref().unwrap().tracks,
        vec![
            GridTrack::MinMax(GridTrackBound::Length(Length::Px(0.0)), GridTrackBound::Fr(1.0));
            3
        ]
    );

    let g3 = &styles[dom.find_by_id("g3").unwrap().0];
    assert_eq!(
        g3.grid_template_columns.as_deref().unwrap().tracks,
        vec![
            GridTrack::Length(Length::Px(220.0)),
            GridTrack::MinMax(GridTrackBound::Length(Length::Px(0.0)), GridTrackBound::Fr(1.0)),
            GridTrack::MinMax(GridTrackBound::Auto, GridTrackBound::Length(Length::Px(260.0))),
        ]
    );
}
