use super::*;
use crate::engine::css::parse_stylesheet;
use crate::engine::html::parse_html;
use crate::engine::layout::layout_document;
use crate::engine::style::resolve_styles;

#[test]
fn emits_clip_border_solid_and_text_commands() {
    let html = r#"
    <html>
      <style>
        .card { background: #ffffff; border: 2px solid #cbd5e1; border-radius: 8px; overflow: hidden; padding: 12px; }
        .accent { border-left: 4px solid #3b82f6; padding-left: 8px; }
      </style>
      <body>
        <div class="card">
          <div class="accent"><a href="uranium://bench">Benchmark</a></div>
        </div>
      </body>
    </html>"#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let styles = resolve_styles(&dom, &sheet);
    let layout = layout_document(&dom, &styles, 800.0, 600.0);
    let cmds = build_display_list(&layout.root, &styles);

    assert!(cmds.iter().any(|c| matches!(c, DisplayCommand::Border { .. })));
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::PushRoundedClip { border_radius, .. } if *border_radius > 5.5
    )));
    assert!(cmds.iter().any(|c| matches!(c, DisplayCommand::PopClip)));
    assert!(cmds.iter().any(|c| matches!(c, DisplayCommand::Text { text, .. } if text == "Benchmark")));
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::SolidRect { rect, color, .. }
            if (rect.width - 4.0).abs() < 0.01 && *color == Color::rgb(0x3b, 0x82, 0xf6)
    )));
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::SolidRect { rect, .. } if (rect.height - 1.0).abs() < 0.01
    )));
}

#[test]
fn emits_image_fixed_layer_and_z_index_paint_order() {
    let html = r#"
    <html>
      <style>
        body { margin: 0; }
        .fixed-hdr { position: fixed; top: 0; left: 0; width: 200px; height: 30px; background: #111111; }
        .front { position: relative; z-index: 5; background: #ff0000; width: 50px; height: 50px; }
        .back { position: relative; z-index: 1; background: #00ff00; width: 50px; height: 50px; }
      </style>
      <body>
        <div class="fixed-hdr">Bar</div>
        <div class="front">Front</div>
        <div class="back">Back</div>
        <img src="uranium://logo.png" width="48" height="48" style="border-radius: 6px;" />
      </body>
    </html>"#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let styles = resolve_styles(&dom, &sheet);
    let layout = layout_document(&dom, &styles, 800.0, 600.0);
    let cmds = build_display_list(&layout.root, &styles);

    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::Image { src, border_radius, .. }
            if src == "uranium://logo.png" && (*border_radius - 6.0).abs() < 0.01
    )));
    assert!(cmds.iter().any(|c| matches!(c, DisplayCommand::PushFixed)));
    assert!(cmds.iter().any(|c| matches!(c, DisplayCommand::PopFixed)));

    // .back (z-index: 1) must paint before .front (z-index: 5)
    let back_pos = cmds
        .iter()
        .position(|c| matches!(c, DisplayCommand::SolidRect { color, .. } if *color == Color::rgb(0, 255, 0)))
        .unwrap();
    let front_pos = cmds
        .iter()
        .position(|c| matches!(c, DisplayCommand::SolidRect { color, .. } if *color == Color::rgb(255, 0, 0)))
        .unwrap();
    assert!(back_pos < front_pos);
}

#[test]
fn emits_box_shadow_linear_gradient_current_color_and_scrollbar() {
    let html = r#"
    <html>
      <style>
        body { margin: 0; }
        .card {
          color: #0ea5e9;
          box-shadow: 0 8px 16px 2px;
          background: linear-gradient(135deg, #1d4ed8, #0891b2);
          border-radius: 12px;
          width: 220px;
          height: 60px;
          overflow: auto;
        }
        .tall { height: 240px; }
      </style>
      <body>
        <div class="card"><div class="tall">ScrollMe</div></div>
      </body>
    </html>"#;
    let dom = parse_html(html);
    let sheet = parse_stylesheet(&dom.extract_styles());
    let styles = resolve_styles(&dom, &sheet);
    let layout = layout_document(&dom, &styles, 800.0, 600.0);
    let card_id = dom.find_first_tag(dom.root, "div").unwrap();

    let mut offsets = HashMap::new();
    offsets.insert(card_id, 40.0);
    let cmds = build_display_list_ex(&layout.root, &styles, &offsets);

    let shadow_idx = cmds
        .iter()
        .position(|c| {
            matches!(
                c,
                DisplayCommand::BoxShadow { color, blur_radius, .. }
                    if *color == Color::rgb(0x0e, 0xa5, 0xe9) && (*blur_radius - 16.0).abs() < 0.01
            )
        })
        .expect("BoxShadow must emit with currentColor fallback");
    let grad_idx = cmds
        .iter()
        .position(|c| matches!(c, DisplayCommand::LinearGradient { angle_deg, .. } if (*angle_deg - 135.0).abs() < 0.01))
        .expect("LinearGradient must emit");
    assert!(shadow_idx < grad_idx, "box-shadow must paint before background gradient");

    // Inner text shifted up by scroll offset 40px
    let cmds_zero = build_display_list(&layout.root, &styles);
    let y0 = cmds_zero
        .iter()
        .find_map(|c| match c {
            DisplayCommand::Text { rect, text, .. } if text == "ScrollMe" => Some(rect.y),
            _ => None,
        })
        .unwrap();
    let y40 = cmds
        .iter()
        .find_map(|c| match c {
            DisplayCommand::Text { rect, text, .. } if text == "ScrollMe" => Some(rect.y),
            _ => None,
        })
        .unwrap();
    assert!((y0 - y40 - 40.0).abs() < 0.1);

    // Slim scrollbar track/thumb rendered inside clip (width=4px)
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::SolidRect { rect, border_radius, .. }
            if (rect.width - 4.0).abs() < 0.01 && (*border_radius - 2.0).abs() < 0.01
    )));
}
