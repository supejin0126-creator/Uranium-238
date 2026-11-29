use uranium_238::engine::css::{parse_stylesheet, ClearMode, FloatMode, Property};
use uranium_238::engine::display_list::build_display_list;
use uranium_238::engine::html::parse_html;
use uranium_238::engine::layout::{find_node_rect, hit_test_layout, layout_document};
use uranium_238::engine::style::resolve_styles;
use uranium_238::engine::{DisplayCommand, PageDocument};

fn layout_html(html: &str, vw: f32, vh: f32) -> (uranium_238::engine::dom::DomTree, Vec<uranium_238::engine::style::ComputedStyle>, uranium_238::engine::layout::LayoutResult) {
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let styles = resolve_styles(&dom, &sheet);
    let res = layout_document(&dom, &styles, vw, vh);
    (dom, styles, res)
}

#[test]
fn parses_float_and_clear_case_insensitively_and_non_inherited() {
    let css = r#"
        .a { FLOAT: LEFT; CLEAR: RIGHT; }
        .b { float: Right; clear: Both; }
        .c { float: none; clear: left; }
        .bad { float: center; clear: sideways; }
    "#;
    let sheet = parse_stylesheet(css);
    assert_eq!(sheet.rules.len(), 3);
    assert!(sheet.rules[0].declarations.iter().any(|d| d.property == Property::Float(FloatMode::Left)));
    assert!(sheet.rules[0].declarations.iter().any(|d| d.property == Property::Clear(ClearMode::Right)));
    assert!(sheet.rules[1].declarations.iter().any(|d| d.property == Property::Float(FloatMode::Right)));
    assert!(sheet.rules[1].declarations.iter().any(|d| d.property == Property::Clear(ClearMode::Both)));
    assert!(sheet.rules[2].declarations.iter().any(|d| d.property == Property::Float(FloatMode::None)));
    assert!(sheet.rules[2].declarations.iter().any(|d| d.property == Property::Clear(ClearMode::Left)));

    let html = r#"<html><body style="margin:0"><div id="p" style="float:left; clear:both"><span id="ch">x</span></div></body></html>"#;
    let dom = parse_html(html);
    let styles = resolve_styles(&dom, &parse_stylesheet(""));
    let p = dom.find_by_id("p").unwrap();
    let ch = dom.find_by_id("ch").unwrap();
    assert_eq!(styles[p.0].float_mode, FloatMode::Left);
    assert_eq!(styles[p.0].clear_mode, ClearMode::Both);
    assert_eq!(styles[ch.0].float_mode, FloatMode::None);
    assert_eq!(styles[ch.0].clear_mode, ClearMode::None);
}

#[test]
fn left_right_floats_stacking_and_wrap_down_when_narrow() {
    let html = r#"
    <html><body style="margin:0">
      <div style="width: 300px;">
        <div id="l1" style="float: left; width: 120px; height: 80px;">L1</div>
        <div id="l2" style="float: left; width: 120px; height: 40px;">L2</div>
        <div id="l3" style="float: left; width: 120px; height: 30px;">L3</div>
        <div id="r1" style="float: right; width: 100px; height: 50px;">R1</div>
      </div>
      <div style="clear: both;"></div>
      <div style="width: 300px;">
        <div id="s1" style="float: left; width: 120px; height: 40px;">S1</div>
        <div id="s2" style="float: left; width: 120px; height: 80px;">S2</div>
        <div id="s3" style="float: left; width: 120px; height: 30px;">S3</div>
      </div>
    </body></html>"#;
    let (dom, _, res) = layout_html(html, 800.0, 600.0);
    let r_l1 = find_node_rect(&dom, &res.root, dom.find_by_id("l1").unwrap()).unwrap();
    let r_l2 = find_node_rect(&dom, &res.root, dom.find_by_id("l2").unwrap()).unwrap();
    let r_l3 = find_node_rect(&dom, &res.root, dom.find_by_id("l3").unwrap()).unwrap();
    let r_r1 = find_node_rect(&dom, &res.root, dom.find_by_id("r1").unwrap()).unwrap();
    let r_s1 = find_node_rect(&dom, &res.root, dom.find_by_id("s1").unwrap()).unwrap();
    let r_s3 = find_node_rect(&dom, &res.root, dom.find_by_id("s3").unwrap()).unwrap();

    assert!((r_l1.x - 0.0).abs() < 0.5 && (r_l1.y - 0.0).abs() < 0.5);
    assert!((r_l2.x - 120.0).abs() < 0.5 && (r_l2.y - 0.0).abs() < 0.5);
    // Remaining width at y=0 is 60px < 120px -> l3 drops below shorter l2 (y=40), beside taller l1 (x=120)
    assert!((r_l3.x - 120.0).abs() < 0.5 && (r_l3.y - 40.0).abs() < 0.5);
    // r1 respects last_float_top (40), drops past l3 (y=70) since 300 - 240 = 60 < 100
    assert!((r_r1.x - 200.0).abs() < 0.5 && r_r1.y >= 70.0 - 0.5);

    // CSS 2.1 Rule 2: s3 cannot move left of active earlier left float s2, so drops to s2 bottom
    assert!((r_s3.x - 0.0).abs() < 0.5);
    assert!((r_s3.y - (r_s1.y + 80.0)).abs() < 0.5);
}

#[test]
fn clear_left_right_both_positions_below_matching_floats() {
    let html = r#"
    <html><body style="margin:0">
      <div style="width: 400px;">
        <div id="fl" style="float: left; width: 100px; height: 50px;">FL</div>
        <div id="fr" style="float: right; width: 100px; height: 110px;">FR</div>
        <div id="cl" style="clear: left; height: 20px;">CL</div>
        <div id="cr" style="clear: right; height: 20px;">CR</div>
      </div>
      <div style="width: 400px;">
        <div style="float: left; width: 80px; height: 90px;">FL2</div>
        <div style="float: right; width: 80px; height: 40px;">FR2</div>
        <div id="cb" style="clear: both; height: 20px;">CB</div>
      </div>
    </body></html>"#;
    let (dom, _, res) = layout_html(html, 800.0, 600.0);
    let r_cl = find_node_rect(&dom, &res.root, dom.find_by_id("cl").unwrap()).unwrap();
    let r_cr = find_node_rect(&dom, &res.root, dom.find_by_id("cr").unwrap()).unwrap();
    let r_cb = find_node_rect(&dom, &res.root, dom.find_by_id("cb").unwrap()).unwrap();

    // clear: left clears FL (50) without waiting for taller FR (110)
    assert!((r_cl.y - 50.0).abs() < 0.5);
    // clear: right clears FR (110)
    assert!((r_cr.y - 110.0).abs() < 0.5);
    // clear: both clears the taller float (90) relative to second container's start (130)
    assert!(r_cb.y >= 130.0 + 90.0 - 0.5);
}

#[test]
fn inline_text_wraps_beside_float_and_recovers_full_width_below() {
    let html = r#"
    <html><body style="margin:0">
      <div style="width: 260px;">
        <p id="para" style="margin:0; font-size: 16px; line-height: 20px;">
          <img id="pic" src="uranium://thumb.png" width="100" height="40" style="float: left;" />
          alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron
        </p>
      </div>
    </body></html>"#;
    let (dom, styles, res) = layout_html(html, 800.0, 600.0);
    let pic = find_node_rect(&dom, &res.root, dom.find_by_id("pic").unwrap()).unwrap();
    assert!((pic.x - 0.0).abs() < 0.5 && (pic.y - 0.0).abs() < 0.5);
    assert!((pic.width - 100.0).abs() < 0.5 && (pic.height - 40.0).abs() < 0.5);

    let cmds = build_display_list(&res.root, &styles);
    let mut beside_xs = Vec::new();
    let mut below_xs = Vec::new();
    let mut max_below_right = 0.0_f32;
    for cmd in &cmds {
        if let DisplayCommand::Text { rect, text, .. } = cmd {
            if !text.trim().is_empty() {
                if rect.y < 40.0 - 0.1 {
                    beside_xs.push(rect.x);
                } else {
                    below_xs.push(rect.x);
                    max_below_right = max_below_right.max(rect.x + rect.width);
                }
            }
        }
    }
    assert!(!beside_xs.is_empty(), "lines beside float must exist");
    assert!(
        beside_xs.iter().all(|&x| x >= 99.5),
        "lines beside 100px left float must start at x >= 100, got {:?}",
        beside_xs
    );
    assert!(!below_xs.is_empty(), "lines below float must exist");
    assert!(
        below_xs.iter().all(|&x| x < 1.0),
        "lines below float must recover full width starting at x=0, got {:?}",
        below_xs
    );
    assert!(
        max_below_right > 160.0,
        "full-width lines below float should span wider than remaining side band"
    );

    // Hit-test finds floated image inside inline run
    let hit = hit_test_layout(&dom, &styles, &res.root, 20.0, 20.0).unwrap();
    assert_eq!(hit.tag, "img");
}

#[test]
fn inline_narrow_float_sliver_drops_text_below_float() {
    let html = r#"
    <html><body style="margin:0">
      <div style="width: 200px;">
        <p style="margin:0; font-size: 16px; line-height: 20px;">
          <span style="float: left; width: 185px; height: 50px;"></span>
          SuperWideWord
        </p>
      </div>
    </body></html>"#;
    let (_, styles, res) = layout_html(html, 800.0, 600.0);
    let cmds = build_display_list(&res.root, &styles);
    let word_cmd = cmds.iter().find_map(|c| match c {
        DisplayCommand::Text { rect, text, .. } if text.contains("SuperWideWord") => Some(*rect),
        _ => None,
    });
    let r = word_cmd.expect("SuperWideWord should not be broken mid-word");
    assert!(r.y >= 50.0 - 0.5, "word should drop below 50px tall float, got y={}", r.y);
    assert!(r.x < 1.0, "dropped word should start at left margin x=0, got x={}", r.x);
}

#[test]
fn bfc_overflow_hidden_contains_floats_and_isolates_siblings() {
    let html = r#"
    <html><body style="margin:0">
      <div style="width: 300px;">
        <div id="non-bfc">
          <div id="f-leak" style="float: left; width: 100px; height: 80px;"></div>
        </div>
        <div id="bfc-beside" style="overflow: hidden; height: 30px;">Beside</div>
      </div>
      <div style="clear: both;"></div>
      <div id="bfc-wrap" style="overflow: hidden; width: 300px;">
        <div style="float: left; width: 90px; height: 120px;"></div>
        <div style="height: 20px;">Short</div>
      </div>
      <div id="after" style="height: 20px;">After</div>
    </body></html>"#;
    let (dom, _, res) = layout_html(html, 800.0, 600.0);
    let r_non = find_node_rect(&dom, &res.root, dom.find_by_id("non-bfc").unwrap()).unwrap();
    let r_beside = find_node_rect(&dom, &res.root, dom.find_by_id("bfc-beside").unwrap()).unwrap();
    let r_wrap = find_node_rect(&dom, &res.root, dom.find_by_id("bfc-wrap").unwrap()).unwrap();
    let r_after = find_node_rect(&dom, &res.root, dom.find_by_id("after").unwrap()).unwrap();

    // Non-BFC block does not expand auto height to enclose floats
    assert!(r_non.height < 1.0, "non-BFC auto height must stay 0, got {}", r_non.height);
    // In-flow BFC child fits into available band beside leaked float
    assert!((r_beside.x - 100.0).abs() < 0.5 && (r_beside.width - 200.0).abs() < 0.5);
    // overflow:hidden BFC expands auto height to enclose 120px float
    assert!((r_wrap.height - 120.0).abs() < 0.5, "BFC should enclose 120px float, got {}", r_wrap.height);
    // Inner float does not leak past BFC boundary
    assert!((r_after.x - 0.0).abs() < 0.5);
    assert!((r_after.y - (r_wrap.y + r_wrap.height)).abs() < 0.5);
}

#[test]
fn bfc_child_drops_below_float_when_too_narrow_and_absolute_ignores_float() {
    let html = r#"
    <html><body style="margin:0">
      <div style="position: relative; width: 300px;">
        <div style="float: left; width: 200px; height: 60px;">F</div>
        <div id="too-wide-bfc" style="overflow: hidden; width: 150px; height: 30px;">Drop</div>
        <div id="abs" style="position: absolute; float: right; top: 5px; left: 10px; width: 40px; height: 20px;">Abs</div>
        <div id="flow" style="height: 20px;">Flow</div>
      </div>
    </body></html>"#;
    let (dom, _, res) = layout_html(html, 800.0, 600.0);
    let r_bfc = find_node_rect(&dom, &res.root, dom.find_by_id("too-wide-bfc").unwrap()).unwrap();
    let r_abs = find_node_rect(&dom, &res.root, dom.find_by_id("abs").unwrap()).unwrap();
    let r_flow = find_node_rect(&dom, &res.root, dom.find_by_id("flow").unwrap()).unwrap();

    // 150px BFC cannot fit in 100px remaining band -> drops below 60px float
    assert!((r_bfc.x - 0.0).abs() < 0.5);
    assert!((r_bfc.y - 60.0).abs() < 0.5);
    // position: absolute ignores float: right and obeys top/left in CB
    assert!((r_abs.x - 10.0).abs() < 0.5 && (r_abs.y - 5.0).abs() < 0.5);
    // Absolute element does not affect flow or float placement
    assert!((r_flow.y - 90.0).abs() < 0.5);
}

#[test]
fn float_shrink_to_fit_and_margin_box_spacing() {
    let html = r#"
    <html><body style="margin:0">
      <div style="width: 500px;">
        <div id="f1" style="float: left; margin: 10px; padding: 5px; height: 40px;">Hi</div>
        <div id="f2" style="float: left; width: 100px; height: 40px;">Next</div>
      </div>
    </body></html>"#;
    let (dom, _, res) = layout_html(html, 800.0, 600.0);
    let r1 = find_node_rect(&dom, &res.root, dom.find_by_id("f1").unwrap()).unwrap();
    let r2 = find_node_rect(&dom, &res.root, dom.find_by_id("f2").unwrap()).unwrap();
    // f1 shrinks to fit text + padding (< 100px) and starts at margin offset (10, 10)
    assert!((r1.x - 10.0).abs() < 0.5 && (r1.y - 10.0).abs() < 0.5);
    assert!(r1.width < 100.0, "auto float should shrink-to-fit, got {}", r1.width);
    // f2 sits right after f1's margin box (x = 10 + r1.width + 10)
    assert!((r2.x - (r1.x + r1.width + 10.0)).abs() < 0.5);

    let doc = PageDocument::render_page(html, "", 800.0, 600.0);
    assert!(!doc.display_list().is_empty());
}
