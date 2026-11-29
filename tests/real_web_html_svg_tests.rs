use std::collections::HashMap;
use std::sync::Arc;

use uranium_238::engine::html::{parse_html, parse_html_serial};
use uranium_238::engine::{DisplayCommand, PageDocument, Rect, TextMeasurer};

struct MockMeasurer;

impl TextMeasurer for MockMeasurer {
    fn char_advance(&self, ch: char, font_size: f32, _bold: bool) -> f32 {
        if ch == ' ' { font_size * 0.3 } else { font_size * 0.5 }
    }

    fn measure_text(&self, text: &str, font_size: f32, bold: bool) -> f32 {
        text.chars().map(|c| self.char_advance(c, font_size, bold)).sum()
    }
}

fn text_cmds(doc: &PageDocument) -> Vec<(String, Rect)> {
    doc.display_list()
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::Text { text, rect, .. } => Some((text.clone(), *rect)),
            _ => None,
        })
        .collect()
}

fn find_id(doc: &PageDocument, id: &str) -> usize {
    doc.inspect_dom_tree()
        .into_iter()
        .find(|n| {
            doc.inspect_node(n.node_id)
                .is_some_and(|ins| ins.id.as_deref() == Some(id))
        })
        .unwrap_or_else(|| panic!("missing #{id}"))
        .node_id
}

fn node_rect(doc: &PageDocument, id: &str) -> Rect {
    let nid = find_id(doc, id);
    doc.inspect_node(nid)
        .unwrap_or_else(|| panic!("missing inspection for #{id}"))
        .rect
}

fn node_display(doc: &PageDocument, id: &str) -> String {
    let nid = find_id(doc, id);
    doc.inspect_node(nid)
        .unwrap_or_else(|| panic!("missing inspection for #{id}"))
        .computed_styles
        .into_iter()
        .find(|(k, _)| k == "display")
        .map(|(_, v)| v)
        .unwrap_or_default()
}

#[test]
fn preserves_inline_whitespace_across_tags_tabs_newlines_and_fast_path() {
    let html = "<!DOCTYPE html><html><body style=\"margin:0;font-size:16px;\">\
        <div id=\"nav\"><a>Actions</a>\n<span>Automate</span>\t<b>any</b>\r\n<em>workflow</em></div>\
        <div id=\"trail\"><span>foo </span><span>bar</span></div>\
        <div id=\"lead\"><span>hello</span><span> world</span></div>\
        <div id=\"multi\"><span>one </span> \t\n\x0C <span> two</span></div>\
        <div id=\"nw\" style=\"white-space:nowrap;\"><span>alpha</span>\t\n  <span>beta</span></div>\
        <div id=\"kr\"><span>안녕</span>\t<span>하세요</span> <span>반갑\t습니다</span></div>\
        <div id=\"nbsp\">a&nbsp;&nbsp;b</div>\
    </body></html>";

    let measurer: Arc<dyn TextMeasurer> = Arc::new(MockMeasurer);
    let doc = PageDocument::render_page_with_measurer(html, 900.0, 600.0, Some(measurer));
    let texts = text_cmds(&doc);

    let find_word = |w: &str| -> Rect {
        texts
            .iter()
            .find(|(t, _)| t.trim() == w)
            .unwrap_or_else(|| panic!("missing text '{w}' in {texts:?}"))
            .1
    };

    // Adjacent inline elements separated by \n, \t, \r\n must have positive horizontal gaps.
    let r_act = find_word("Actions");
    let r_auto = find_word("Automate");
    let r_any = find_word("any");
    let r_wf = find_word("workflow");
    assert!((r_act.y - r_auto.y).abs() < 1.0);
    assert!(r_auto.x > r_act.x + r_act.width + 1.0, "Actions/Automate glued: {r_act:?} vs {r_auto:?}");
    assert!(r_any.x > r_auto.x + r_auto.width + 1.0, "Automate/any glued: {r_auto:?} vs {r_any:?}");
    assert!(r_wf.x > r_any.x + r_any.width + 1.0, "any/workflow glued: {r_any:?} vs {r_wf:?}");

    // Trailing space inside first inline span stays before second span.
    let foo_item = texts.iter().find(|(t, _)| t.starts_with("foo")).expect("foo");
    let bar_item = texts.iter().find(|(t, _)| t == "bar").expect("bar");
    assert!(
        foo_item.0 == "foo " || bar_item.1.x > foo_item.1.x + foo_item.1.width + 1.0,
        "trailing space lost: {foo_item:?} vs {bar_item:?}"
    );

    // Leading space inside second inline span stays after first span (merged into " world" or gapped).
    let hello_r = find_word("hello");
    let world_item = texts.iter().find(|(t, _)| t.trim() == "world").expect("world");
    assert!(
        world_item.0 == " world" || world_item.1.x > hello_r.x + hello_r.width + 1.0,
        "leading space lost: {hello_r:?} vs {world_item:?}"
    );

    // Multiple consecutive whitespace chars across inline boundaries collapse to a single space.
    let one_r = texts.iter().find(|(t, _)| t.starts_with("one")).expect("one").1;
    let two_r = find_word("two");
    let gap_one_two = two_r.x - (one_r.x + one_r.width);
    assert!((-0.5..=6.0).contains(&gap_one_two), "unexpected multi-space gap {gap_one_two}");

    // white-space: nowrap collapses tabs/newlines into single space on one line.
    let alpha_r = find_word("alpha");
    let beta_r = find_word("beta");
    assert!((alpha_r.y - beta_r.y).abs() < 1.0);
    assert!(beta_r.x > alpha_r.x + alpha_r.width + 1.0);

    // Non-ASCII Korean + tab whitespace preserved; &nbsp;&nbsp; not collapsed.
    let kr1 = find_word("안녕");
    let kr2 = find_word("하세요");
    assert!(kr2.x > kr1.x + kr1.width + 1.0);
    assert!(texts.iter().any(|(t, _)| t == "a\u{00A0}\u{00A0}b"), "NBSP must not collapse: {texts:?}");
}

#[test]
fn block_inside_inline_link_separates_lines_and_parallel_html_preserves_ws() {
    let html = r#"<!DOCTYPE html><html><body style="margin:0;font-size:16px;">
        <a href="/features/actions"><div>Actions</div><div>Automate any workflow</div></a>
        <a href="/features/packages"><div>Packages</div>Host and manage</a>
    </body></html>"#;
    let doc = PageDocument::render_page(html, "", 800.0, 400.0);
    let texts = text_cmds(&doc);
    let r_act = texts.iter().find(|(t, _)| t == "Actions").expect("Actions").1;
    let r_auto = texts
        .iter()
        .find(|(t, _)| t == "Automate any workflow")
        .expect("Automate any workflow")
        .1;
    assert!(r_auto.y > r_act.y + 4.0, "block child inside <a> must break line: {r_act:?} vs {r_auto:?}");
    let r_pkg = texts.iter().find(|(t, _)| t == "Packages").expect("Packages").1;
    let r_host = texts
        .iter()
        .find(|(t, _)| t == "Host and manage")
        .expect("Host and manage")
        .1;
    assert!(r_host.y > r_pkg.y + 4.0, "trailing text after block in <a> must break line");

    // Parallel HTML parser (>128KB) must preserve inline whitespace identically to serial parser.
    let mut big = String::from("<!DOCTYPE html><html><body>");
    for i in 0..2_600 {
        big.push_str("<div><a>Actions</a>\n<span>Automate ");
        big.push_str(&i.to_string());
        big.push_str("</span>\t<em>workflow</em></div>");
    }
    big.push_str("</body></html>");
    assert!(big.len() > 130 * 1024);
    let par = parse_html(&big);
    let ser = parse_html_serial(&big);
    assert_eq!(par.collect_text(par.root), ser.collect_text(ser.root));
}

#[test]
fn hides_default_hidden_html_and_svg_containers() {
    let html = r##"<!DOCTYPE html><html><body style="margin:0;">
        <p id="vis">VisibleText</p>
        <div id="h-attr" hidden>HiddenAttrText</div>
        <template id="tpl"><p>TemplateText</p></template>
        <datalist id="dl"><option>DatalistOpt</option></datalist>
        <dialog id="dlg-closed"><p>ClosedDialogText</p></dialog>
        <dialog id="dlg-open" open><p>OpenDialogText</p></dialog>
        <noscript id="ns"><p>NoScriptText</p></noscript>
        <svg id="svg-defs" width="32" height="32" viewBox="0 0 32 32">
            <defs id="el-defs"><rect x="0" y="0" width="32" height="32" fill="#ef4444"/></defs>
            <symbol id="el-sym"><circle cx="16" cy="16" r="10" fill="#ef4444"/></symbol>
            <clipPath id="el-clip"><rect x="0" y="0" width="10" height="10" fill="#ef4444"/></clipPath>
            <linearGradient id="el-lg"><rect x="0" y="0" width="10" height="10" fill="#ef4444"/></linearGradient>
            <radialGradient id="el-rg"><rect x="0" y="0" width="10" height="10" fill="#ef4444"/></radialGradient>
            <mask id="el-mask"><rect x="0" y="0" width="10" height="10" fill="#ef4444"/></mask>
            <pattern id="el-pat"><rect x="0" y="0" width="10" height="10" fill="#ef4444"/></pattern>
            <marker id="el-mark"><rect x="0" y="0" width="10" height="10" fill="#ef4444"/></marker>
            <metadata id="el-meta"><rect x="0" y="0" width="10" height="10" fill="#ef4444"/></metadata>
            <desc id="el-desc">SvgDescText</desc>
            <title>SvgTitleText</title>
            <style>.x { fill: red; }</style>
            <g>
                <defs><rect x="0" y="0" width="32" height="32" fill="#ef4444"/></defs>
                <rect x="4" y="4" width="24" height="24" fill="#10b981"/>
            </g>
        </svg>
    </body></html>"##;

    let doc = PageDocument::render_page(html, "", 800.0, 600.0);
    let texts: Vec<String> = text_cmds(&doc).into_iter().map(|(t, _)| t).collect();
    assert!(texts.iter().any(|t| t == "VisibleText"));
    assert!(texts.iter().any(|t| t == "OpenDialogText"));
    for forbidden in [
        "HiddenAttrText",
        "TemplateText",
        "DatalistOpt",
        "ClosedDialogText",
        "NoScriptText",
        "SvgDescText",
        "SvgTitleText",
    ] {
        assert!(!texts.iter().any(|t| t.contains(forbidden)), "{forbidden} must stay hidden");
    }

    for id in [
        "h-attr", "tpl", "dl", "dlg-closed", "ns", "el-defs", "el-sym", "el-clip", "el-lg",
        "el-rg", "el-mask", "el-pat", "el-mark", "el-meta", "el-desc",
    ] {
        assert_eq!(node_display(&doc, id), "none", "#{id} should default to display:none");
    }
    assert_eq!(node_display(&doc, "dlg-open"), "block");

    // Only the green visible <rect> should render inside #svg-defs; none of the red defs shapes.
    let has_red = doc.display_list().iter().any(|c| match c {
        DisplayCommand::SolidRect { color, .. } | DisplayCommand::Circle { fill: color, .. } => {
            color.r == 0xef && color.g == 0x44 && color.b == 0x44
        }
        _ => false,
    });
    let has_green = doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::SolidRect { color, .. } if color.r == 0x10 && color.g == 0xb9 && color.b == 0x81
    ));
    assert!(!has_red, "SVG non-rendered containers must not emit shapes");
    assert!(has_green, "visible SVG <rect> inside <g> must render");
}

#[test]
fn svg_and_img_intrinsic_sizing_prevents_runaway_and_honors_html_attrs() {
    let html = r##"<!DOCTYPE html><html><body style="margin:0;font-size:20px;">
        <div>
            <svg id="s-huge" viewBox="0 0 1024 1024"><rect x="0" y="0" width="1024" height="1024" fill="#38bdf8"/></svg>
            <svg id="s-wide" VIEWBOX="0 0 512 256"><rect x="0" y="0" width="512" height="256" fill="#38bdf8"/></svg>
            <svg id="s-small" viewBox="0 0 32 20"><rect x="0" y="0" width="32" height="20" fill="#38bdf8"/></svg>
            <svg id="s-bare"></svg>
            <svg id="s-pct" width="100%" height="100%" viewBox="0 0 800 800"></svg>
        </div>
        <div>
            <svg id="s-px" width="40px" height="22px" viewBox="0 0 40 22"></svg>
            <svg id="s-em" width="2em" height="1.5em" viewBox="0 0 20 15"></svg>
            <svg id="s-rem" width="2rem" height="2rem" viewBox="0 0 32 32"></svg>
            <svg id="s-css" width="16" height="16" style="width:48px;height:36px;" viewBox="0 0 16 16"></svg>
        </div>
        <div>
            <img id="i-px" src="a.png" width="140px" height="60px" />
            <img id="i-num" src="b.png" width="90" height="45" />
            <img id="i-css" src="c.png" width="90px" height="45px" style="width:50px;height:25px;" />
            <img id="i-ratio" src="wide.png" width="100px" />
        </div>
    </body></html>"##;

    let mut doc = PageDocument::render_page(html, "", 1000.0, 800.0);
    let mut sizes = HashMap::new();
    sizes.insert("wide.png".to_owned(), (200u32, 100u32));
    doc.update_image_sizes(&sizes, 1000.0, 800.0);

    assert_eq!(node_display(&doc, "s-huge"), "inline-block");
    assert_eq!(node_display(&doc, "i-px"), "inline-block");

    let r_huge = node_rect(&doc, "s-huge");
    assert!((r_huge.width - 24.0).abs() < 0.5 && (r_huge.height - 24.0).abs() < 0.5, "got {r_huge:?}");

    let r_wide = node_rect(&doc, "s-wide");
    assert!((r_wide.width - 24.0).abs() < 0.5 && (r_wide.height - 12.0).abs() < 0.5, "got {r_wide:?}");
    assert!((r_huge.y - r_wide.y).abs() < 10.0 && r_wide.x > r_huge.x, "inline-block SVGs sit side-by-side");

    let r_small = node_rect(&doc, "s-small");
    assert!((r_small.width - 32.0).abs() < 0.5 && (r_small.height - 20.0).abs() < 0.5, "got {r_small:?}");

    let r_bare = node_rect(&doc, "s-bare");
    assert!((r_bare.width - 20.0).abs() < 0.5 && (r_bare.height - 20.0).abs() < 0.5, "got {r_bare:?}");

    let r_pct = node_rect(&doc, "s-pct");
    assert!((r_pct.width - 24.0).abs() < 0.5 && (r_pct.height - 24.0).abs() < 0.5, "got {r_pct:?}");

    let r_px = node_rect(&doc, "s-px");
    assert!((r_px.width - 40.0).abs() < 0.5 && (r_px.height - 22.0).abs() < 0.5, "got {r_px:?}");

    let r_em = node_rect(&doc, "s-em");
    assert!((r_em.width - 40.0).abs() < 0.5 && (r_em.height - 30.0).abs() < 0.5, "got {r_em:?}");

    let r_rem = node_rect(&doc, "s-rem");
    assert!((r_rem.width - 32.0).abs() < 0.5 && (r_rem.height - 32.0).abs() < 0.5, "got {r_rem:?}");

    let r_css = node_rect(&doc, "s-css");
    assert!((r_css.width - 48.0).abs() < 0.5 && (r_css.height - 36.0).abs() < 0.5, "got {r_css:?}");

    let ri_px = node_rect(&doc, "i-px");
    assert!((ri_px.width - 140.0).abs() < 0.5 && (ri_px.height - 60.0).abs() < 0.5, "got {ri_px:?}");

    let ri_num = node_rect(&doc, "i-num");
    assert!((ri_num.width - 90.0).abs() < 0.5 && (ri_num.height - 45.0).abs() < 0.5, "got {ri_num:?}");

    let ri_css = node_rect(&doc, "i-css");
    assert!((ri_css.width - 50.0).abs() < 0.5 && (ri_css.height - 25.0).abs() < 0.5, "got {ri_css:?}");

    let ri_ratio = node_rect(&doc, "i-ratio");
    assert!((ri_ratio.width - 100.0).abs() < 0.5 && (ri_ratio.height - 50.0).abs() < 0.5, "got {ri_ratio:?}");
}
