use std::sync::Arc;
use std::thread;

use uranium_238::engine::{DisplayCommand, PageDocument, TextMeasurer};
use uranium_238::font::FontAtlas;
use uranium_238::gpu::{BatchBuffer, ViewportMetrics};
use uranium_238::net;
use uranium_238::shell::{BrowserShell, KeyAction, CHROME_TOP_HEIGHT};

fn assert_balanced_display_stacks(cmds: &[DisplayCommand]) {
    let mut clip_depth = 0isize;
    let mut opacity_depth = 0isize;
    let mut fixed_depth = 0isize;
    for cmd in cmds {
        match cmd {
            DisplayCommand::PushClip { .. } | DisplayCommand::PushRoundedClip { .. } => {
                clip_depth += 1;
            }
            DisplayCommand::PopClip => {
                clip_depth -= 1;
                assert!(clip_depth >= 0, "PopClip underflow");
            }
            DisplayCommand::PushOpacity { .. } => {
                opacity_depth += 1;
            }
            DisplayCommand::PopOpacity => {
                opacity_depth -= 1;
                assert!(opacity_depth >= 0, "PopOpacity underflow");
            }
            DisplayCommand::PushFixed => {
                fixed_depth += 1;
            }
            DisplayCommand::PopFixed => {
                fixed_depth -= 1;
                assert!(fixed_depth >= 0, "PopFixed underflow");
            }
            _ => {}
        }
    }
    assert_eq!(clip_depth, 0, "unbalanced PushClip/PopClip");
    assert_eq!(opacity_depth, 0, "unbalanced PushOpacity/PopOpacity");
    assert_eq!(fixed_depth, 0, "unbalanced PushFixed/PopFixed");
}

#[test]
fn viewport_culling_preserves_fixed_elements_and_balanced_stacks() {
    let html = r##"<!DOCTYPE html><html><head><style>
      body { margin: 0; padding: 0; background: #0b1120; color: #f8fafc; }
      .nav { position: fixed; top: 0; left: 0; width: 100%; height: 40px; background: #1e293b; }
      .top-sec { height: 1400px; overflow: hidden; border-radius: 8px; opacity: 0.7; padding: 20px; }
      .mid-sec { height: 900px; overflow: hidden; border-radius: 10px; opacity: 0.85; padding: 20px; }
      .bot-sec { height: 2200px; overflow: hidden; border-radius: 8px; opacity: 0.6; padding: 20px; }
    </style></head><body>
      <div class="nav">FIXED_NAVBAR_VISIBLE</div>
      <div class="top-sec"><p>TOP_OFFSCREEN_MARKER</p></div>
      <div class="mid-sec"><p>MID_VISIBLE_MARKER</p></div>
      <div class="bot-sec"><p>BOTTOM_OFFSCREEN_MARKER</p></div>
    </body></html>"##;

    let mut atlas = FontAtlas::new();
    let measurer: Arc<dyn TextMeasurer> = atlas.text_measurer();
    let doc = PageDocument::render_page_with_measurer(html, 1024.0, 600.0, Some(measurer));

    let culled = doc.display_list_for_viewport(1450.0, 1024.0, 600.0);
    assert_balanced_display_stacks(&culled);

    let texts: Vec<&str> = culled
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        texts.iter().any(|t| t.contains("FIXED_NAVBAR_VISIBLE")),
        "fixed elements must survive viewport culling at scroll_y=1450"
    );
    assert!(
        texts.iter().any(|t| t.contains("MID_VISIBLE_MARKER")),
        "visible mid-page section must be rendered"
    );
    assert!(
        !texts.iter().any(|t| t.contains("TOP_OFFSCREEN_MARKER")),
        "far-above section should be culled"
    );
    assert!(
        !texts.iter().any(|t| t.contains("BOTTOM_OFFSCREEN_MARKER")),
        "far-below section should be culled"
    );

    let vp = ViewportMetrics {
        logical_w: 1024.0,
        logical_h: 600.0,
        phys_w: 1024,
        phys_h: 600,
        scale_factor: 1.0,
    };
    let mut batch = BatchBuffer::new();
    batch.build(&culled, &mut atlas, vp);
    assert!(!batch.instances.is_empty());
}

#[test]
fn font_text_measurer_is_thread_safe_and_shell_culls_bench_100k_quads() {
    let mut atlas = FontAtlas::new();
    let measurer: Arc<dyn TextMeasurer> = atlas.text_measurer();

    let results: Vec<(f32, f32)> = thread::scope(|s| {
        let mut handles = Vec::new();
        for _ in 0..4 {
            let m = Arc::clone(&measurer);
            handles.push(s.spawn(move || {
                let w_ascii = m.measure_text("Uranium-238 Parallel Layout Benchmark 123", 14.0, false);
                let w_ko = m.measure_text("한글 텍스트 실측 메트릭 테스트", 16.0, true);
                (w_ascii, w_ko)
            }));
        }
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(results[0].0 > 50.0 && results[0].1 > 50.0);
    for pair in &results[1..] {
        assert_eq!(*pair, results[0]);
    }

    let mut shell = BrowserShell::new("uranium://bench-100k", 1280.0, 800.0);
    shell.set_text_measurer(Some(measurer));
    let full_cmds = shell.active().doc.display_list().len();
    let frame_cmds = shell.build_frame_commands();
    assert!(
        frame_cmds.len() * 10 < full_cmds,
        "viewport-culled frame commands ({}) must be << full 100k display list ({})",
        frame_cmds.len(),
        full_cmds
    );
    assert_balanced_display_stacks(&frame_cmds);

    let vp = ViewportMetrics {
        logical_w: 1280.0,
        logical_h: 800.0,
        phys_w: 1280,
        phys_h: 800,
        scale_factor: 1.0,
    };
    let mut batch = BatchBuffer::new();
    batch.build(&frame_cmds, &mut atlas, vp);
    assert!(!batch.instances.is_empty());
    assert!(batch.instances.len() < 15_000);
}

#[test]
fn incremental_hover_focus_and_input_updates_remain_consistent() {
    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    let _ = shell.handle_mouse_move(160.0, CHROME_TOP_HEIGHT + 160.0);
    assert!(!shell.active().doc.is_dirty());

    shell.handle_key_action(KeyAction::FocusNext);
    assert!(shell.active().doc.focused_node_info().is_some());
    assert!(!shell.active().doc.is_dirty());

    // Focus search input and type text incrementally
    let input_rect = shell
        .active()
        .doc
        .display_list()
        .iter()
        .find_map(|c| match c {
            DisplayCommand::Text { rect, text, .. } if text.contains("예: bench") => Some(*rect),
            _ => None,
        })
        .expect("search input rendered");
    shell.handle_click(input_rect.x + 12.0, CHROME_TOP_HEIGHT + input_rect.y + 6.0);
    assert!(shell.active().doc.focused_is_text_input());
    shell.handle_text_input("parallel");
    let texts: Vec<String> = shell
        .build_frame_commands()
        .into_iter()
        .filter_map(|c| match c {
            DisplayCommand::Text { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert!(texts.iter().any(|t| t.contains("parallel")));
}

#[test]
fn bench_1m_generates_one_million_nodes_and_culls_cleanly() {
    let fetched = net::fetch_url("uranium://bench-1m").expect("uranium://bench-1m must fetch");
    assert!(fetched.bytes > 10_000_000);

    let mut atlas = FontAtlas::new();
    let measurer: Arc<dyn TextMeasurer> = atlas.text_measurer();
    let doc = PageDocument::render_page_with_measurer(&fetched.html, 1280.0, 800.0, Some(measurer));

    let count = doc.dom_node_count();
    assert!(
        (980_000..=1_020_000).contains(&count),
        "expected uranium://bench-1m DOM count in 980,000..=1,020,000, got {count}"
    );
    assert!(doc.content_height() > 100_000.0);

    let full_len = doc.display_list().len();
    let culled_top = doc.display_list_for_viewport(0.0, 1280.0, 800.0);
    let culled_mid = doc.display_list_for_viewport(50_000.0, 1280.0, 800.0);
    assert_balanced_display_stacks(&culled_top);
    assert_balanced_display_stacks(&culled_mid);
    assert!(
        culled_top.len() * 50 < full_len,
        "1M viewport culling top ({}) must be << full ({})",
        culled_top.len(),
        full_len
    );
    assert!(
        culled_mid.len() * 50 < full_len,
        "1M viewport culling mid ({}) must be << full ({})",
        culled_mid.len(),
        full_len
    );

    let vp = ViewportMetrics {
        logical_w: 1280.0,
        logical_h: 800.0,
        phys_w: 1280,
        phys_h: 800,
        scale_factor: 1.0,
    };
    let mut batch = BatchBuffer::new();
    batch.build(&culled_mid, &mut atlas, vp);
    assert!(!batch.instances.is_empty());
    assert!(batch.instances.len() < 20_000);
}
