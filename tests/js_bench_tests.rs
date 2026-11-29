use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use uranium_238::engine::css::{parse_stylesheet, ClearMode, FloatMode};
use uranium_238::engine::html::parse_html;
use uranium_238::engine::style::resolve_styles;
use uranium_238::engine::{ConsoleLevel, DisplayCommand, JsFetchRequest, PageDocument, TextMeasurer};
use uranium_238::font::FontAtlas;
use uranium_238::gpu::{BatchBuffer, ViewportMetrics};
use uranium_238::net::{self, NetError};
use uranium_238::shell::{BrowserShell, CHROME_TOP_HEIGHT};

fn collect_frame_texts(shell: &BrowserShell) -> Vec<String> {
    shell
        .build_frame_commands()
        .into_iter()
        .filter_map(|cmd| match cmd {
            DisplayCommand::Text { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

fn find_rendered_text_center(shell: &BrowserShell, needle: &str) -> (f32, f32) {
    shell
        .build_frame_commands()
        .into_iter()
        .find_map(|cmd| match cmd {
            DisplayCommand::Text { rect, text, .. }
                if rect.y >= CHROME_TOP_HEIGHT && rect.y < 800.0 && text.contains(needle) =>
            {
                Some((rect.x + rect.width * 0.5, rect.y + rect.height * 0.5))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("rendered button/text containing {needle:?} not found"))
}

fn click_element(shell: &mut BrowserShell, label: &str) {
    let (x, y) = find_rendered_text_center(shell, label);
    shell.handle_click(x, y);
}

fn assert_zero_error_logs(shell: &BrowserShell, stage: &str) {
    let errs: Vec<_> = shell
        .active()
        .doc
        .console_logs()
        .iter()
        .filter(|e| e.level == ConsoleLevel::Error)
        .collect();
    assert!(errs.is_empty(), "unexpected JS ConsoleLevel::Error at {stage}: {errs:?}");
}

#[test]
fn js_bench_route_portal_links_css_features_and_webfont_load() {
    let page = net::fetch_url("uranium://js-bench").expect("uranium://js-bench must load");
    assert_eq!(page.status, 200);
    assert!(page.html.contains("@font-face"));
    assert!(page.html.contains("BenchMono"));
    assert!(page.html.contains("data:font/ttf;base64,"));
    assert!(page.html.contains("float: left"));
    assert!(page.html.contains("float: right"));
    assert!(page.html.contains("clear: both"));
    assert!(page.html.contains("@keyframes"));
    assert!(page.html.contains("transition:"));
    assert!(page.html.contains("class BenchTask extends BaseRunner"));
    assert!(page.html.contains("async function runBenchTick"));

    let welcome = net::fetch_url("uranium://welcome").expect("welcome must load");
    assert!(welcome.html.contains("uranium://js-bench"));
    let search = net::fetch_url("uranium://search?q=js-bench").expect("search must match js-bench");
    assert!(search.html.contains("uranium://js-bench"));

    let mut atlas = FontAtlas::new();
    let mut shell = BrowserShell::new("uranium://js-bench", 1280.0, 800.0);
    shell.set_text_measurer(Some(atlas.text_measurer()));
    assert_eq!(shell.active().doc.extract_font_faces().len(), 1);
    assert!(
        shell.apply_pending_web_fonts(&mut atlas),
        "BenchMono data:font/ttf @font-face must register and relayout cleanly"
    );
    assert!(
        shell.network_log.iter().all(|e| e.error.is_none()),
        "BenchMono load must emit 0 network errors: {:?}",
        shell.network_log
    );

    let measurer = atlas.text_measurer();
    let adv_i = measurer.char_advance_family('i', 20.0, false, Some("benchmono"));
    let adv_w = measurer.char_advance_family('W', 20.0, false, Some("benchmono"));
    assert!((adv_i - 12.0).abs() < 0.05 && (adv_i - adv_w).abs() < 0.05);

    let mut quads = Vec::new();
    atlas.layout_text_run_with_family("FPS 60.0 ms", [0.0, 0.0], 16.0, false, 1.0, Some("benchmono"), &mut quads);
    assert!(!quads.is_empty(), "BenchMono glyphs must rasterize into quads");

    let doc_direct = PageDocument::render_page(&page.html, "", 1280.0, 800.0);
    assert!(doc_direct.extract_font_faces()[0].family == "BenchMono");
    assert!(doc_direct.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::PushFontFamily { family } if family.as_ref() == "benchmono"
    )));
}

#[test]
fn js_bench_live_ticks_float_layout_animations_and_interactive_controls() {
    let mut atlas = FontAtlas::new();
    let mut shell = BrowserShell::new("uranium://js-bench", 1280.0, 800.0);
    shell.set_text_measurer(Some(atlas.text_measurer()));
    let _ = shell.apply_pending_web_fonts(&mut atlas);

    assert_zero_error_logs(&shell, "initial load");
    assert!(shell.active().doc.has_active_animations(), "pulse/sweep @keyframes must be active");
    assert!(shell.active().doc.has_pending_js_work(), "rAF loop must be scheduled on load");

    // Verify float: left, float: right, and clear: both rules exist in CSS and apply to layout
    let html_src = net::fetch_url("uranium://js-bench").unwrap().html;
    let dom_parsed = parse_html(&html_src);
    let sheet = parse_stylesheet(&dom_parsed.extract_styles());
    assert!(sheet.rules.iter().any(|r| r.declarations.iter().any(|d| format!("{:?}", d.property).contains("Float(Left)"))));
    assert!(sheet.rules.iter().any(|r| r.declarations.iter().any(|d| format!("{:?}", d.property).contains("Float(Right)"))));
    assert!(sheet.rules.iter().any(|r| r.declarations.iter().any(|d| format!("{:?}", d.property).contains("Clear(Both)"))));
    let styles = resolve_styles(&dom_parsed, &sheet);
    assert!(styles.iter().any(|s| s.float_mode == FloatMode::Right));
    assert!(styles.iter().any(|s| s.float_mode == FloatMode::Left));
    assert!(styles.iter().any(|s| s.clear_mode == ClearMode::Both));

    let nodes = shell.active().doc.inspect_dom_tree();
    let badge_node = nodes
        .iter()
        .find(|n| n.label.contains(".card-badge"))
        .expect("card-badge floated node must exist");
    let badge_info = shell.active().doc.inspect_node(badge_node.node_id).unwrap();
    let card_nodes: Vec<_> = nodes
        .iter()
        .filter(|n| n.label.contains(".bench-card"))
        .collect();
    assert_eq!(card_nodes.len(), 8);
    let c0 = shell.active().doc.inspect_node(card_nodes[0].node_id).unwrap();
    let c1 = shell.active().doc.inspect_node(card_nodes[1].node_id).unwrap();
    assert!(c1.rect.x > c0.rect.x, "float: left cards must sit side by side");
    assert!(badge_info.rect.x > c0.rect.x + 20.0, "float: right badge must sit right of card start");
    let clear_node = nodes
        .iter()
        .rev()
        .find(|n| n.label.contains(".clear-line"))
        .expect("clear-line node must exist");
    let clear_info = shell.active().doc.inspect_node(clear_node.node_id).unwrap();
    assert!(clear_info.rect.y >= c0.rect.y + c0.rect.height - 1.0, "clear: both must drop below floated cards");

    // Advance 3 rAF ticks -> ticks increment, stage telemetry populates, 0 errors
    for _ in 0..3 {
        shell.pump_js_and_network(16);
    }
    assert_zero_error_logs(&shell, "after 3 rAF ticks");
    let t1 = collect_frame_texts(&shell);
    assert!(t1.iter().any(|t| t.contains("Tick #4 (Light (1x))")));
    assert!(t1.iter().any(|t| t.contains("Map:8 Set:")));
    assert!(t1.iter().any(|t| t.contains("Errors: 0")));
    assert!(t1.iter().any(|t| t.contains("FPS")));
    for lbl in ["ES6+ Data:", "Async Stages:", "querySelectorAll:", "DOM Mutate:", "Total Tick:"] {
        assert!(t1.iter().any(|t| t.contains(lbl)), "stage HUD label {lbl} must render");
    }

    let cmds = shell.build_frame_commands();
    let mut batcher = BatchBuffer::new();
    batcher.build(
        &cmds,
        &mut atlas,
        ViewportMetrics { logical_w: 1280.0, logical_h: 800.0, phys_w: 1280, phys_h: 800, scale_factor: 1.0 },
    );
    assert!(!batcher.instances.is_empty(), "GPU BatchBuffer must emit quads for uranium://js-bench");

    // Switch to Heavy (2x) -> 16 floated cards
    click_element(&mut shell, "Heavy (2x)");
    assert_zero_error_logs(&shell, "after Heavy (2x)");
    let t_heavy = collect_frame_texts(&shell);
    assert!(t_heavy.iter().any(|t| t.contains("Heavy (2x) | RUNNING")));
    assert!(t_heavy.iter().any(|t| t.contains("16 floated cards")));
    assert!(t_heavy.iter().any(|t| t.contains("Map:16 Set:")));

    // Switch to Extreme (3x) -> 24 floated cards within 100k step budget
    click_element(&mut shell, "Extreme (3x)");
    assert_zero_error_logs(&shell, "after Extreme (3x)");
    let t_ext = collect_frame_texts(&shell);
    assert!(t_ext.iter().any(|t| t.contains("Extreme (3x) | RUNNING")));
    assert!(t_ext.iter().any(|t| t.contains("24 floated cards")));
    assert!(t_ext.iter().any(|t| t.contains("Map:24 Set:")));

    // Pause loop via Start / Pause -> PAUSED and rAF stops advancing ticks
    click_element(&mut shell, "Start / Pause");
    assert_zero_error_logs(&shell, "after Pause");
    assert!(collect_frame_texts(&shell).iter().any(|t| t.contains("Extreme (3x) | PAUSED")));
    assert!(!shell.active().doc.has_pending_js_work(), "pausing must clear pending rAF loop");
    let paused_ticks = shell.tabs[shell.active_tab].doc.eval_js("state.ticks").unwrap();
    shell.pump_js_and_network(48);
    assert_eq!(shell.tabs[shell.active_tab].doc.eval_js("state.ticks").unwrap(), paused_ticks);

    // Run Burst while paused -> advances by +3 ticks cleanly within 100k VM step limit
    let before_burst: usize = paused_ticks.parse().unwrap();
    click_element(&mut shell, "Run Burst");
    assert_zero_error_logs(&shell, "after Run Burst");
    let after_burst: usize = shell.tabs[shell.active_tab].doc.eval_js("state.ticks").unwrap().parse().unwrap();
    assert_eq!(after_burst, before_burst + 3);
    assert_eq!(shell.tabs[shell.active_tab].doc.eval_js("state.errors").unwrap(), "0");

    // Reset -> returns to Light (1x), 8 cards, ticks = 0
    click_element(&mut shell, "Reset");
    assert_zero_error_logs(&shell, "after Reset");
    assert_eq!(shell.tabs[shell.active_tab].doc.eval_js("state.ticks").unwrap(), "0");
    assert!(collect_frame_texts(&shell).iter().any(|t| t.contains("Reset to Light (1x) · 8 floated cards")));

    // Resume via Start / Pause -> running again and ticks advance on pump
    click_element(&mut shell, "Start / Pause");
    assert!(collect_frame_texts(&shell).iter().any(|t| t.contains("Light (1x) | RUNNING")));
    shell.pump_js_and_network(16);
    assert_eq!(shell.tabs[shell.active_tab].doc.eval_js("state.ticks").unwrap(), "1");
    assert_zero_error_logs(&shell, "after Resume");
}

#[test]
fn external_http_origin_blocked_from_navigating_or_requesting_js_bench() {
    for origin in ["http://example.com/page", "https://untrusted.test/app", "http://127.0.0.1:8080/"] {
        assert!(!net::is_link_navigation_allowed(origin, "uranium://js-bench"));
        assert!(!net::is_subresource_allowed(origin, "uranium://js-bench"));
        assert!(matches!(
            net::fetch_font_for_page(origin, "uranium://js-bench"),
            Err(NetError::Blocked(_))
        ));
        assert!(matches!(
            net::fetch_image_for_page(origin, "uranium://js-bench"),
            Err(NetError::Blocked(_))
        ));

        let req = JsFetchRequest {
            request_id: 1,
            url: "uranium://js-bench".to_string(),
            method: "GET".to_string(),
            headers: Vec::new(),
            body: None,
        };
        let (resp, log) = net::execute_js_fetch(1, origin, &req, None);
        assert!(!resp.ok && resp.body.is_err(), "JS fetch from {origin} to uranium://js-bench must fail");
        assert_eq!(log.status, 0);
        assert!(log.error.is_some());
    }

    // End-to-end BrowserShell check: http:// page trying to click a link or fetch uranium://js-bench stays blocked
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind boundary server");
    let addr = listener.local_addr().unwrap();
    let srv = thread::spawn(move || {
        if let Ok((mut s, _)) = listener.accept() {
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf);
            let html = r#"<!DOCTYPE html><html><head><style>
                @font-face { font-family: 'LeakFont'; src: url('uranium://js-bench'); }
              </style></head><body>
                <a href="uranium://js-bench">BlockedLink</a>
                <p id="f-out">PENDING</p>
                <script>
                  fetch("uranium://js-bench").then(() => {
                    document.getElementById("f-out").textContent = "ALLOWED";
                  }).catch(() => {
                    document.getElementById("f-out").textContent = "BLOCKED";
                  });
                </script>
              </body></html>"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                html.len(),
                html
            );
            let _ = s.write_all(resp.as_bytes());
        }
    });

    let page_url = format!("http://{addr}/");
    let mut shell = BrowserShell::new(&page_url, 1024.0, 768.0);
    shell.pump_js_and_network(20);
    assert!(collect_frame_texts(&shell).iter().any(|t| t.contains("BLOCKED")));
    assert!(shell.network_log.iter().any(|e| e.url == "uranium://js-bench" && e.error.is_some()));

    click_element(&mut shell, "BlockedLink");
    assert_eq!(shell.active().url, page_url, "clicking link from http:// to uranium://js-bench must not navigate");
    let _ = srv.join();
}
