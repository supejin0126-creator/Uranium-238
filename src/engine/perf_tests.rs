use std::collections::HashSet;
use std::sync::Arc;

use super::css::parse_stylesheet;
use super::html::parse_html;
use super::style::{resolve_styles_sequential, resolve_styles_with_state};
use super::{DisplayCommand, PageDocument, TextMeasurer};

struct FixedWidthMeasurer(f32);

impl TextMeasurer for FixedWidthMeasurer {
    fn char_advance(&self, _ch: char, _font_size: f32, _bold: bool) -> f32 {
        self.0
    }
    fn measure_text(&self, text: &str, _font_size: f32, _bold: bool) -> f32 {
        text.chars().count() as f32 * self.0
    }
}

fn assert_stacks_balanced(cmds: &[DisplayCommand]) {
    let (mut clip, mut op, mut fixed) = (0isize, 0isize, 0isize);
    for cmd in cmds {
        match cmd {
            DisplayCommand::PushClip { .. } | DisplayCommand::PushRoundedClip { .. } => clip += 1,
            DisplayCommand::PopClip => {
                clip -= 1;
                assert!(clip >= 0, "PopClip underflow");
            }
            DisplayCommand::PushOpacity { .. } => op += 1,
            DisplayCommand::PopOpacity => {
                op -= 1;
                assert!(op >= 0, "PopOpacity underflow");
            }
            DisplayCommand::PushFixed => fixed += 1,
            DisplayCommand::PopFixed => {
                fixed -= 1;
                assert!(fixed >= 0, "PopFixed underflow");
            }
            _ => {}
        }
    }
    assert_eq!(clip, 0, "unbalanced PushClip/PopClip");
    assert_eq!(op, 0, "unbalanced PushOpacity/PopOpacity");
    assert_eq!(fixed, 0, "unbalanced PushFixed/PopFixed");
}

#[test]
fn parallel_style_matches_sequential_bit_for_bit_above_threshold() {
    let mut html = String::with_capacity(128 * 1024);
    html.push_str(
        r#"<!DOCTYPE html><html><head><style>
        :root { --accent: #38bdf8; --bg: #0f172a; }
        body { background: var(--bg); color: #e2e8f0; margin: 0; }
        .sec { margin: 8px 0; padding: 6px; border: 1px solid #1e293b; }
        .sec:nth-child(even) { background: #132038; }
        .sec:nth-child(odd) .badge { color: var(--accent); font-weight: bold; }
        .sec:hover { border-color: #38bdf8; }
        .chk:checked + span { color: #10b981; }
        </style></head><body><main>"#,
    );
    for i in 0..220 {
        html.push_str(&format!(
            r#"<section class="sec" id="s{i}"><span class="badge">B{i}</span><p>Item <em>{i}</em></p><input class="chk" type="checkbox"/><span>Lbl{i}</span></section>"#
        ));
    }
    html.push_str("</main></body></html>");

    let dom = parse_html(&html);
    assert!(dom.node_count() >= 1500, "must exceed PARALLEL_STYLE_THRESHOLD");
    let sheet = parse_stylesheet(&dom.extract_styles());
    let hovered = dom.find_by_id("s10");
    let focused = dom.find_by_id("s20");
    let checked = HashSet::new();

    let seq = resolve_styles_sequential(&dom, &sheet, 1280.0, 800.0, hovered, focused, &checked);
    let par = resolve_styles_with_state(&dom, &sheet, 1280.0, 800.0, hovered, focused, &checked);
    assert_eq!(seq.len(), par.len());
    for i in 0..seq.len() {
        assert_eq!(seq[i], par[i], "style mismatch at node {i}");
    }
}

#[test]
fn incremental_dirty_hover_focus_and_text_measurer_accuracy() {
    let html = r#"<!DOCTYPE html><html><head><style>
        body { margin: 0; padding: 0; background: #0f172a; color: #e2e8f0; }
        .card { width: 200px; height: 40px; background: #1e293b; }
        .card:hover { background: #2563eb; }
        .fixed-bar { position: fixed; top: 0; left: 0; width: 100%; height: 28px; background: #111827; }
        .tall { height: 1200px; overflow: hidden; border-radius: 6px; opacity: 0.8; }
    </style></head><body>
        <div class="fixed-bar">FIXED_TOP</div>
        <div id="c1" class="card">Hello</div>
        <div class="tall"><p>OFFSCREEN_UPPER</p></div>
        <div class="tall"><p>VISIBLE_LOWER</p></div>
    </body></html>"#;

    let mut doc = PageDocument::render_page_with_measurer(
        html,
        800.0,
        600.0,
        Some(Arc::new(FixedWidthMeasurer(10.0))),
    );
    assert!(!doc.is_dirty());

    // Text "Hello" (5 chars * 10px = 50px) must use FixedWidthMeasurer
    let hello_w = doc
        .display_list()
        .iter()
        .find_map(|c| match c {
            DisplayCommand::Text { rect, text, .. } if text == "Hello" => Some(rect.width),
            _ => None,
        })
        .expect("Hello text rendered");
    assert!((hello_w - 50.0).abs() < 0.01, "expected 50.0, got {hello_w}");

    // Switching measurer marks dirty until relayout clears it
    doc.set_text_measurer(Some(Arc::new(FixedWidthMeasurer(20.0))));
    assert!(doc.is_dirty());
    doc.relayout(800.0, 600.0);
    assert!(!doc.is_dirty());
    let hello_w2 = doc
        .display_list()
        .iter()
        .find_map(|c| match c {
            DisplayCommand::Text { rect, text, .. } if text == "Hello" => Some(rect.width),
            _ => None,
        })
        .unwrap();
    assert!((hello_w2 - 100.0).abs() < 0.01, "expected 100.0, got {hello_w2}");

    // Incremental hover update: paint-only change updates style/DL and clears dirty
    // (y=32.0 clears the 28px fixed-bar overlay at top)
    let changed = doc.set_hover_at(50.0, 32.0, 0.0);
    assert!(changed);
    assert!(!doc.is_dirty());
    assert!(doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::SolidRect { color, .. } if color.r == 0x25 && color.g == 0x63 && color.b == 0xeb
    )));

    // mark_dirty_style toggles is_dirty() until flushed
    doc.mark_dirty_style();
    assert!(doc.is_dirty());
    doc.relayout(800.0, 600.0);
    assert!(!doc.is_dirty());

    // Viewport culling preserves fixed layer, balanced clip/opacity stacks, and culls upper tall box
    let culled = doc.display_list_for_viewport(1280.0, 800.0, 600.0);
    assert_stacks_balanced(&culled);
    let texts: Vec<&str> = culled
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(texts.iter().any(|t| t.contains("FIXED_TOP")));
    assert!(texts.iter().any(|t| t.contains("VISIBLE_LOWER")));
    assert!(!texts.iter().any(|t| t.contains("OFFSCREEN_UPPER")));
}

#[test]
fn measurer_aba_pointer_reuse_body_hover_and_general_sibling_over_64() {
    // 1. ABA pointer-reuse safety: drop and recreate Arc<dyn TextMeasurer> on the same thread
    let html_aba = r#"<html><body style="margin:0"><p>ABCDE</p></body></html>"#;
    let mut doc = PageDocument::render_page_with_measurer(
        html_aba,
        800.0,
        200.0,
        Some(Arc::new(FixedWidthMeasurer(9.0))),
    );
    let text_w = |d: &PageDocument| -> f32 {
        d.display_list()
            .iter()
            .find_map(|c| match c {
                DisplayCommand::Text { rect, text, .. } if text == "ABCDE" => Some(rect.width),
                _ => None,
            })
            .unwrap()
    };
    assert!((text_w(&doc) - 45.0).abs() < 0.01);
    doc.set_text_measurer(None);
    doc.set_text_measurer(Some(Arc::new(FixedWidthMeasurer(17.0))));
    doc.relayout(800.0, 200.0);
    assert!((text_w(&doc) - 85.0).abs() < 0.01);

    // Consecutive independent documents on the same thread (possible heap address reuse)
    let w1 = {
        let d1 = PageDocument::render_page_with_measurer(
            html_aba,
            800.0,
            200.0,
            Some(Arc::new(FixedWidthMeasurer(11.0))),
        );
        text_w(&d1)
    };
    let w2 = {
        let d2 = PageDocument::render_page_with_measurer(
            html_aba,
            800.0,
            200.0,
            Some(Arc::new(FixedWidthMeasurer(23.0))),
        );
        text_w(&d2)
    };
    assert!((w1 - 55.0).abs() < 0.01);
    assert!((w2 - 115.0).abs() < 0.01);

    // 2. body:hover AND .card:hover inside <main>
    let mut hover_html = String::from(
        r#"<html><head><style>
        body { margin: 0; background: #111111; }
        body:hover { background: #223344; }
        .card { height: 24px; background: #1e293b; }
        .card:hover { background: #10b981; }
        </style></head><body><main>"#,
    );
    for i in 0..40 {
        hover_html.push_str(&format!(r#"<div class="card">Card {i}</div>"#));
    }
    hover_html.push_str("</main></body></html>");
    let mut hdoc = PageDocument::render_page(&hover_html, "", 800.0, 600.0);
    assert!(hdoc.set_hover_at(50.0, 12.0, 0.0));
    assert!(hdoc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::SolidRect { color, .. } if color.r == 0x22 && color.g == 0x33 && color.b == 0x44
    )));
    assert!(hdoc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::SolidRect { color, .. } if color.r == 0x10 && color.g == 0xb9 && color.b == 0x81
    )));

    // 3. `~` general sibling combinator updates sibling #70 (> 64) on :checked activation
    let mut sib_html = String::from(
        r#"<html><head><style>
        #cb:checked ~ .far { color: #22c55e; }
        </style></head><body><input id="cb" type="checkbox" />"#,
    );
    for i in 0..75 {
        if i == 70 {
            sib_html.push_str(r#"<div class="far">FAR_SIB_70</div>"#);
        } else {
            sib_html.push_str("<div>pad</div>");
        }
    }
    sib_html.push_str("</body></html>");
    let mut sdoc = PageDocument::render_page(&sib_html, "", 800.0, 600.0);
    let cb_id = sdoc.dom.find_by_id("cb").unwrap().0;
    assert!(sdoc.activate_control(cb_id));
    assert!(sdoc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, color, .. }
            if text == "FAR_SIB_70" && color.r == 0x22 && color.g == 0xc5 && color.b == 0x5e
    )));

    // 4a. Inline opacity scales both BoxBg fill & border alpha
    let op_html = r#"<html><body style="margin:0"><span style="opacity:0.5;background:#ff0000;border:1px solid #0000ff">Hi</span></body></html>"#;
    let op_doc = PageDocument::render_page(op_html, "", 400.0, 200.0);
    assert!(op_doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::SolidRect { color, .. } if color.r == 255 && color.g == 0 && color.b == 0 && (126..=129).contains(&color.a)
    )));
    assert!(op_doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Border { color, .. } if color.r == 0 && color.g == 0 && color.b == 255 && (126..=129).contains(&color.a)
    )));

    // 4b. Inline a:hover adding background on previously transparent inline creates BoxBg
    // 4c. Focused inline <a> without border preserves synthesized blue focus ring
    let inl_html = r#"<html><head><style>
        body { margin: 0; }
        a { color: #0ea5e9; }
        a:hover { background: #2563eb; }
    </style></head><body><a id="lnk" href="uranium://arch">HoverAndFocusLink</a></body></html>"#;
    let mut idoc = PageDocument::render_page(inl_html, "", 400.0, 200.0);
    assert!(idoc.set_hover_at(20.0, 10.0, 0.0));
    assert!(idoc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::SolidRect { color, .. } if color.r == 0x25 && color.g == 0x63 && color.b == 0xeb
    )));
    let lnk_id = idoc.dom.find_by_id("lnk").unwrap().0;
    assert!(idoc.focus_node(Some(lnk_id)));
    assert!(idoc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Border { color, .. } if color.r == 59 && color.g == 130 && color.b == 246
    )));

    // 5. Hover adding box-shadow refreshes CullBounds so viewport culling includes shadow
    let sh_html = r#"<html><head><style>
        body { margin: 0; }
        #sh { height: 40px; background: #1e293b; }
        #sh:hover { box-shadow: 0 30px 20px 10px #38bdf8; }
        .pad { height: 1000px; }
    </style></head><body><div id="sh">ShadowBox</div><div class="pad"></div></body></html>"#;
    let mut shdoc = PageDocument::render_page(sh_html, "", 400.0, 200.0);
    assert!(shdoc.set_hover_at(20.0, 10.0, 0.0));
    // Viewport starts at y=60, below box bottom (40), but within shadow reach (40+30+20+10=100).
    let vp_cmds = shdoc.display_list_for_viewport(60.0, 200.0, 0.0);
    assert!(vp_cmds.iter().any(|c| matches!(c, DisplayCommand::BoxShadow { .. })));
}
