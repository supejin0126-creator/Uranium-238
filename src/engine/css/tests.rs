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
