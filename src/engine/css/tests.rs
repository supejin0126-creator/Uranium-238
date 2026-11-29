use std::collections::HashMap;

use super::*;

#[test]
fn parses_selectors_specificity_and_colors() {
    let css = r#"
        /* comment */
        #hero.banner > h1.title {
            color: #1e293b;
            background-color: rgba(255, 255, 255, 0.5);
            padding: 12px 24px;
            border: 1px solid #cbd5e1;
            border-radius: 8px;
            display: flex;
            gap: 16px;
        }
        a:hover { color: red; }
    "#;
    let sheet = parse_stylesheet(css);
    assert_eq!(sheet.rules.len(), 2);
    let r0 = &sheet.rules[0];
    assert_eq!(
        r0.selectors[0].specificity,
        Specificity {
            ids: 1,
            classes: 2,
            tags: 1
        }
    );
    assert_eq!(
        parse_color("#0f8"),
        Some(Color::rgba(0, 255, 136, 255))
    );
    assert_eq!(
        parse_color("hsl(120, 100%, 50%)"),
        Some(Color::rgb(0, 255, 0))
    );
}

#[test]
fn quote_aware_comments_selectors_background_none_and_media_cap() {
    let css = r#"
        a[title="{not-a-block}/*keep*/"] { background: none; color: #123456 !important; }
        @media (max-width: 500px) { .mobile { display: none; } }
        @media screen { .desk { display: flex; } }
    "#;
    let sheet = parse_stylesheet(css);
    assert_eq!(sheet.rules.len(), 3);
    assert!(sheet.rules[0].declarations.iter().any(|d| matches!(
        d.property,
        Property::BackgroundColor(c) if c == Color::rgba(0, 0, 0, 0)
    )));
    assert!(sheet.rules[0].declarations.iter().any(|d| d.important));
    assert!(sheet.media_matches(&sheet.rules[1].media_chain, 400.0, 800.0));
    assert!(!sheet.media_matches(&sheet.rules[1].media_chain, 1280.0, 800.0));
    assert_eq!(
        sheet.rules[2].selectors[0].subject().unwrap().classes,
        vec!["desk"]
    );

    // Deeply nested @media must be bounded by MAX_CSS_MEDIA_DEPTH
    let mut deep = String::new();
    for _ in 0..40 {
        deep.push_str("@media screen { ");
    }
    deep.push_str(".too-deep { color: red; }");
    for _ in 0..40 {
        deep.push_str(" }");
    }
    let deep_sheet = parse_stylesheet(&deep);
    assert!(deep_sheet.rules.is_empty());
}

#[test]
fn custom_vars_cycle_detection_and_phase2_properties() {
    let mut vars = HashMap::new();
    vars.insert("--fg".into(), "#10b981".into());
    vars.insert("--border".into(), "2px solid var(--fg)".into());
    vars.insert("--cyc1".into(), "var(--cyc2)".into());
    vars.insert("--cyc2".into(), "var(--cyc1)".into());

    assert_eq!(
        resolve_css_vars("var(--border)", &vars).as_deref(),
        Some("2px solid #10b981")
    );
    assert_eq!(
        resolve_css_vars("var(--missing, #ffffff)", &vars).as_deref(),
        Some("#ffffff")
    );
    assert_eq!(resolve_css_vars("var(--cyc1)", &vars), None);

    let css = r#"
        .fixed-bar { position: fixed; z-index: 42; cursor: pointer; display: table; }
        .btn:hover, .inp:focus { color: var(--fg); }
    "#;
    let sheet = parse_stylesheet(css);
    assert!(sheet.has_hover_rules());
    assert!(sheet.has_focus_rules());
    assert!(sheet.rules[0].declarations.iter().any(|d| matches!(
        d.property,
        Property::Position(Position::Fixed)
    )));
    assert!(sheet.rules[0].declarations.iter().any(|d| matches!(
        d.property,
        Property::ZIndex(ZIndex::Value(42))
    )));
    assert!(sheet.rules[0].declarations.iter().any(|d| matches!(
        d.property,
        Property::Cursor(Cursor::Pointer)
    )));
}

#[test]
fn utf8_korean_css_values_and_at_rules_do_not_panic() {
    let css = r#"
        @한글 { .ignored { color: red; } }
        @media 한글조건 { .ignored2 { color: blue; } }
        :root {
            --font: 맑은고딕 !important;
            --한글변수: #38bdf8;
            --색상: var(--한글변수);
        }
        .box {
            font-family: 맑은고딕;
            width: 가나다;
            height: 한글px;
            border-color: #한글;
            color: var(--색상);
        }
    "#;
    let sheet = parse_stylesheet(css);
    assert!(sheet.rules.iter().any(|r| {
        r.selectors
            .iter()
            .any(|s| s.segments.iter().any(|(_, c)| c.classes.contains(&"box".into())))
    }));
    assert_eq!(parse_color("#한글"), None);
    assert_eq!(parse_length("가나다"), None);
    assert!(!MediaQuery::parse("@맑은").matches(1280.0, 800.0));

    let mut vars = HashMap::new();
    vars.insert("--글꼴".to_owned(), "맑은고딕".to_owned());
    let mut scratch = String::new();
    assert_eq!(
        resolve_css_vars_fast("var(--글꼴)", &vars, &mut scratch),
        Some("맑은고딕")
    );
}

#[test]
fn malformed_background_inverted_parens_never_panic() {
    assert_eq!(values::parse_background_color_fallback(")("), None);
    assert_eq!(values::parse_background_color_fallback(") ("), None);
    assert_eq!(values::parse_background_color_fallback("))(("), None);
    assert_eq!(values::parse_background_color_fallback(")red("), None);
    assert_eq!(
        values::parse_background_color_fallback(") red ("),
        Some(Color::rgb(255, 0, 0))
    );
    assert_eq!(
        values::parse_background_color_fallback("linear-gradient)to right, #38bdf8("),
        None
    );

    let css = r#"
        body { background: )(; }
        .a { background: ) (; background-color: )(; }
        .b { background: ))red((; }
        .c { background: ) #38bdf8 (; }
    "#;
    let sheet = parse_stylesheet(css);
    assert_eq!(sheet.rules.len(), 1);
    assert!(sheet.rules[0].declarations.iter().any(|d| matches!(
        d.property,
        Property::BackgroundColor(c) if c == Color::rgb(0x38, 0xbd, 0xf8)
    )));

    let html = format!("<style>{css}</style><div class=\"b\">Mal</div><div class=\"c\">안전</div>");
    let doc = crate::engine::PageDocument::render_page(&html, "", 1280.0, 800.0);
    assert!(doc.display_list().iter().any(|cmd| matches!(
        cmd,
        crate::engine::DisplayCommand::SolidRect { color, .. }
            if *color == Color::rgb(0x38, 0xbd, 0xf8)
    )));
}

#[test]
fn calc_grid_box_shadow_linear_gradient_and_checked_parsing() {
    let sheet = parse_stylesheet(
        r#"
        .box {
            display: grid;
            grid-template-columns: repeat(3, 1fr) minmax(120px, 1fr);
            grid-template-rows: 40px auto;
            gap: calc(8px + 4px) 16px;
            width: calc(100% - 24px);
            padding: calc((10px + 2em) * 2 / 4);
            box-shadow: 0 10px 24px 2px rgba(0, 0, 0, 0.45);
            background: linear-gradient(135deg, #1d4ed8, #0891b2);
        }
        .spanner {
            display: inline-grid;
            grid-template-columns: repeat(auto-fit, minmax(140px, 1fr));
            grid-column: span 2;
            grid-row: 1 / -1;
            box-shadow: 4px 6px;
            background-image: linear-gradient(to right, #ff0000 0%, #0000ff 100%);
        }
        .bad {
            width: calc(10px / 0);
            height: calc(10px * 2px);
            box-shadow: inset 0 2px 4px #000000;
        }
        input:checked { border-color: #10b981; }
    "#,
    );
    assert_eq!(sheet.rules.len(), 4);

    let r0 = &sheet.rules[0].declarations;
    assert!(r0
        .iter()
        .any(|d| matches!(d.property, Property::Display(Display::Grid))));
    assert!(r0.iter().any(|d| matches!(
        d.property,
        Property::Width(LengthOrAuto::Length(Length::Calc(id)))
            if {
                let c = CalcLength::get(id);
                (c.percent - 100.0).abs() < 0.01 && (c.px + 24.0).abs() < 0.01
            }
    )));
    assert!(r0.iter().any(|d| matches!(
        d.property,
        Property::PaddingTop(Length::Calc(id))
            if {
                let c = CalcLength::get(id);
                (c.px - 5.0).abs() < 0.01 && (c.em - 1.0).abs() < 0.01
            }
    )));
    assert!(r0.iter().any(|d| matches!(
        d.property,
        Property::RowGap(Length::Calc(id)) if (CalcLength::get(id).px - 12.0).abs() < 0.01
    )));
    assert!(r0.iter().any(|d| matches!(
        d.property,
        Property::GridTemplateColumns(ref gt) if gt.tracks.len() == 4
    )));
    assert!(r0.iter().any(|d| matches!(
        d.property,
        Property::BoxShadow(Some(sh)) if (sh.blur_radius - 24.0).abs() < 0.01 && (sh.spread_radius - 2.0).abs() < 0.01
    )));
    assert!(r0.iter().any(|d| matches!(
        d.property,
        Property::BackgroundImage(Some(lg))
            if (lg.angle_deg - 135.0).abs() < 0.01 && lg.start_color == Color::rgb(0x1d, 0x4e, 0xd8)
    )));

    let r1 = &sheet.rules[1].declarations;
    assert!(r1
        .iter()
        .any(|d| matches!(d.property, Property::Display(Display::InlineGrid))));
    assert!(r1.iter().any(|d| matches!(
        d.property,
        Property::GridColumn(GridPlacement { span: Some(2), .. })
    )));
    assert!(r1.iter().any(|d| matches!(
        d.property,
        Property::GridRow(GridPlacement {
            start: Some(1),
            end: Some(-1),
            ..
        })
    )));
    assert!(r1.iter().any(|d| matches!(
        d.property,
        Property::BoxShadow(Some(sh)) if sh.color.is_none()
    )));
    assert!(r1.iter().any(|d| matches!(
        d.property,
        Property::BackgroundImage(Some(lg))
            if (lg.angle_deg - 90.0).abs() < 0.01 && lg.end_color == Color::rgb(0, 0, 255)
    )));

    // Division by zero & length*length fail safely; inset shadow is safely ignored (None)
    let r2 = &sheet.rules[2].declarations;
    assert!(!r2
        .iter()
        .any(|d| matches!(d.property, Property::Width(_) | Property::Height(_))));
    assert!(r2
        .iter()
        .any(|d| matches!(d.property, Property::BoxShadow(None))));

    assert!(sheet.rules[3].selectors[0]
        .subject()
        .unwrap()
        .pseudos
        .contains(&PseudoClass::Checked));
}

#[test]
fn length_is_compact_8_bytes_and_calc_table_deduplicates() {
    assert!(std::mem::size_of::<Length>() <= 8);
    assert!(std::mem::size_of::<LengthOrAuto>() <= 8);
    let a = Length::calc(CalcLength {
        px: 12.0,
        percent: 50.0,
        ..CalcLength::zero()
    });
    let b = Length::calc(CalcLength {
        px: 12.0,
        percent: 50.0,
        em: -0.0,
        ..CalcLength::zero()
    });
    assert_eq!(a, b);
    assert!((a.resolve_calc(200.0, 1280.0, 800.0).unwrap() - 112.0).abs() < 0.01);
    assert_eq!(Length::Px(5.0).resolve_calc(200.0, 1280.0, 800.0), None);
}
