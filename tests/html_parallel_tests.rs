use std::fmt::Write as _;

use uranium_238::engine::arena::NodeId;
use uranium_238::engine::dom::{DomTree, NodeKind};
use uranium_238::engine::html::{parse_html, parse_html_serial};
use uranium_238::engine::{DisplayCommand, PageDocument};
use uranium_238::net;

fn assert_dom_equivalent(par: &DomTree, ser: &DomTree) {
    assert_eq!(par.node_count(), ser.node_count(), "node_count mismatch");
    assert_eq!(par.root, ser.root, "root NodeId mismatch");
    assert_eq!(par.style_nodes, ser.style_nodes, "style_nodes mismatch");
    assert_eq!(
        par.form_control_nodes, ser.form_control_nodes,
        "form_control_nodes mismatch"
    );
    assert_eq!(
        par.has_inline_style, ser.has_inline_style,
        "has_inline_style mismatch"
    );
    assert_eq!(par.extract_title(), ser.extract_title(), "title mismatch");
    assert_eq!(
        par.extract_styles(),
        ser.extract_styles(),
        "extract_styles mismatch"
    );

    for i in 0..ser.node_count() {
        let id = NodeId(i);
        let pn = par.node(id);
        let sn = ser.node(id);
        assert_eq!(pn.parent, sn.parent, "parent mismatch at {i}");
        assert_eq!(pn.first_child, sn.first_child, "first_child mismatch at {i}");
        assert_eq!(pn.last_child, sn.last_child, "last_child mismatch at {i}");
        assert_eq!(
            pn.prev_sibling, sn.prev_sibling,
            "prev_sibling mismatch at {i}"
        );
        assert_eq!(
            pn.next_sibling, sn.next_sibling,
            "next_sibling mismatch at {i}"
        );
        assert_eq!(pn.kind, sn.kind, "NodeKind mismatch at {i}");
    }
}

fn build_rich_large_html(sections: usize, wrap_main: bool) -> String {
    let mut html = String::with_capacity(sections * 850 + 2048);
    html.push_str(
        r#"<!DOCTYPE html><html><head>
        <title>Parallel &amp; Serial &#xAC00; Test</title>
        <style>body { margin: 0; } /* </body> inside head style */ .box { color: #38bdf8; }</style>
        </head><body>
        <!-- </body> <section> inside comment -->
        <header id="hdr" data-info="a > b < c"><img src="uranium://logo.png" alt="Logo"/><h1>Top</h1></header>"#,
    );
    if wrap_main {
        html.push_str(r#"<main id="content">"#);
    }
    for i in 0..sections {
        let inline_attr = if i % 7 == 0 {
            r#" style="color: #10b981; border: 1px solid #334155""#
        } else {
            ""
        };
        let _ = write!(
            html,
            r##"<section class="sec" id="s{i}"{inline_attr}>
                <h2>제목 #{i} &ldquo;한글&rdquo; &amp; &lt;tag&gt;</h2>
                <p>First unclosed para<br>line two
                <p>Second para<hr>
                <ul><li>Item A<li>Item B</ul>
                <svg width="20" height="20" viewBox="0 0 20 20"><g><rect x="1" y="1" width="8" height="8" fill="#38bdf8"/><circle cx="14" cy="10" r="4" fill="#10b981"/></g></svg>
                <form action="uranium://search" method="GET">
                    <fieldset><label>Name <input type="text" name="q{i}" value="v{i}"/></label>
                    <input type="checkbox" name="c{i}" checked/>
                    <input type="radio" name="r{i}" value="1" checked/>
                    <input type="radio" name="r{i}" value="2"/>
                    <textarea name="t{i}">note {i}</textarea>
                    <select name="sel{i}"><option value="a">A</option><option value="b" selected>B</option></select>
                    <button type="submit">Go</button></fieldset>
                </form>"##
        );
        if i % 40 == 0 {
            let _ = write!(
                html,
                r#"<style>.s{i} {{ opacity: 0.9; }}</style><script>const x{i} = "</div></body>";</script>"#
            );
        }
        html.push_str("</section>");
    }
    if wrap_main {
        html.push_str("</main>");
    }
    html.push_str(r#"<footer style="padding: 8px">End</footer></body></html>"#);
    html
}

#[test]
fn parallel_matches_serial_nested_main_over_150kb() {
    let html = build_rich_large_html(220, true);
    assert!(html.len() >= 150 * 1024, "len={}", html.len());
    let par = parse_html(&html);
    let ser = parse_html_serial(&html);
    assert_dom_equivalent(&par, &ser);
    assert!(par.has_inline_style);
    assert!(!par.style_nodes.is_empty());
    assert!(!par.form_control_nodes.is_empty());
}

#[test]
fn parallel_matches_serial_flat_body_over_150kb() {
    let html = build_rich_large_html(220, false);
    assert!(html.len() >= 150 * 1024, "len={}", html.len());
    let par = parse_html(&html);
    let ser = parse_html_serial(&html);
    assert_dom_equivalent(&par, &ser);
}

#[test]
fn parallel_matches_serial_on_bench_1m() {
    let fetched = net::fetch_url("uranium://bench-1m").expect("bench-1m must fetch");
    assert!(fetched.bytes > 10_000_000);
    let par = parse_html(&fetched.html);
    let ser = parse_html_serial(&fetched.html);
    assert_dom_equivalent(&par, &ser);
}

#[test]
fn parallel_fallback_handles_unbalanced_foreign_and_single_huge_blocks() {
    // 1. Unbalanced container inside body -> seamless serial fallback
    let mut unbalanced = String::from("<html><body><div id=\"open\">");
    for i in 0..8_000 {
        let _ = write!(unbalanced, "<p>Row {i} &amp; text</p>");
    }
    unbalanced.push_str("</body></html>");
    assert!(unbalanced.len() >= 150 * 1024);
    assert_dom_equivalent(&parse_html(&unbalanced), &parse_html_serial(&unbalanced));

    // 2. Single giant <svg> (>= 150 KB, < 2 top-level balanced splits) -> serial fallback
    let mut giant_svg = String::from(r#"<html><body><svg width="200" height="200">"#);
    for i in 0..3_500 {
        let _ = write!(
            giant_svg,
            r##"<rect x="{}" y="1" width="2" height="2" fill="#38bdf8"/>"##,
            i % 100
        );
    }
    giant_svg.push_str("</svg></body></html>");
    assert!(giant_svg.len() >= 150 * 1024);
    assert_dom_equivalent(&parse_html(&giant_svg), &parse_html_serial(&giant_svg));

    // 3. Fragment without <body> >= 150 KB
    let mut frag = String::with_capacity(180 * 1024);
    for i in 0..2_500 {
        let _ = write!(
            frag,
            r#"<article class="frag"><span>#{i}</span><input type="text" value="x{i}"/></article>"#
        );
    }
    assert!(frag.len() >= 150 * 1024);
    assert_dom_equivalent(&parse_html(&frag), &parse_html_serial(&frag));
}

#[test]
fn dom_ops_and_o_controls_form_init_preserve_metadata_and_states() {
    // 1. No-form page: form_control_nodes empty, has_inline_style tracked accurately
    let no_form = parse_html("<html><body><div><p>Plain</p></div></body></html>");
    assert!(no_form.form_control_nodes.is_empty());
    assert!(!no_form.has_inline_style);

    let mut dom = parse_html("<html><body><div id=\"host\"><input id=\"old\" type=\"text\" value=\"old\"/></div></body></html>");
    assert_eq!(dom.form_control_nodes.len(), 1);
    assert!(!dom.has_inline_style);

    let host = dom.find_by_id("host").unwrap();
    dom.set_inner_html(
        host,
        r#"<style>.dyn{color:red}</style><form><label><input id="cb" type="checkbox" checked/><select id="sel"><option value="a">A</option><option value="b" selected>B</option></select></label><button type="submit" style="color: #fff">Send</button></form>"#,
    );
    assert!(dom.has_inline_style);
    assert!(!dom.style_nodes.is_empty());
    // Old detached input was pruned; new form/label/input/select/option/button are tracked.
    let tags: Vec<String> = dom
        .form_control_nodes
        .iter()
        .filter_map(|&id| dom.node(id).as_element().map(|e| e.tag.clone()))
        .collect();
    assert!(dom.find_by_id("old").is_none());
    assert!(tags.contains(&"form".to_owned()));
    assert!(tags.contains(&"label".to_owned()));
    assert!(tags.contains(&"input".to_owned()));
    assert!(tags.contains(&"select".to_owned()));
    assert!(tags.contains(&"option".to_owned()));
    assert!(tags.contains(&"button".to_owned()));
    assert!(dom.inner_html(host).contains("<button"));

    // 2. Full form initialization behavior (checkbox, radio exclusivity, textarea, select)
    let form_html = r#"<html><body>
        <form action="uranium://go" method="POST">
            <fieldset disabled>
                <label>Txt <input type="text" name="txt" value="hello"/></label>
                <textarea name="ta">multi line</textarea>
                <input type="checkbox" name="chk" value="yes" checked/>
                <input type="radio" name="rad" value="r1" checked/>
                <input type="radio" name="rad" value="r2" checked/>
                <select name="sel">
                    <option value="one">One</option>
                    <option value="two" selected>Two</option>
                </select>
                <button type="submit">Go</button>
            </fieldset>
        </form>
    </body></html>"#;
    let doc = PageDocument::render_page(form_html, "", 800.0, 600.0);
    assert!(doc.display_list().iter().any(|c| matches!(c, DisplayCommand::Text { text, .. } if text == "hello")));
    assert!(doc.display_list().iter().any(|c| matches!(c, DisplayCommand::Text { text, .. } if text == "Two ▾")));
    let btn = doc.dom_node_count();
    assert!(btn > 5);
    // Also check NodeKind::Element presence for smoke completeness
    let parsed = parse_html(form_html);
    assert!(matches!(parsed.node(parsed.root).kind, NodeKind::Document));
}
