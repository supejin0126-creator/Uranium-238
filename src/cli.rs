use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use uranium_238::engine::{DisplayCommand, PageDocument, TextMeasurer};
use uranium_238::font::{FontAtlas, GlyphQuad};
use uranium_238::net;
use uranium_238::storage::BrowserStorage;

pub fn run_headless_bench(args: &[String]) -> i32 {
    let custom_iters: Option<usize> = args
        .windows(2)
        .find(|w| w[0] == "--iters")
        .and_then(|w| w[1].parse().ok())
        .map(|n: usize| n.max(1));

    let custom_url = args
        .windows(2)
        .find(|w| w[0] == "--url")
        .map(|w| w[1].as_str());

    let targets: Vec<(&str, usize)> = match custom_url {
        Some(u) => vec![(u, custom_iters.unwrap_or(50))],
        None => vec![
            ("uranium://welcome", custom_iters.unwrap_or(50)),
            ("uranium://bench", custom_iters.unwrap_or(50)),
            ("uranium://arch", custom_iters.unwrap_or(50)),
            ("uranium://bench-100k", custom_iters.unwrap_or(5)),
            ("uranium://bench-1m", custom_iters.unwrap_or(1)),
        ],
    };

    println!("=== Uranium-238 Headless Engine Benchmark (1280x800) ===");

    let mut font_atlas = FontAtlas::new();
    let mut glyph_scratch = Vec::with_capacity(512);

    for (url, iters) in targets {
        if let Err(code) = benchmark_target(url, iters, &mut font_atlas, &mut glyph_scratch) {
            return code;
        }
    }

    0
}

pub fn run_bench_100k(args: &[String]) -> i32 {
    let iters: usize = args
        .windows(2)
        .find(|w| w[0] == "--iters")
        .and_then(|w| w[1].parse().ok())
        .unwrap_or(5)
        .max(1);

    println!("=== Uranium-238 ~100,000 Diverse DOM Node Benchmark ({iters} iterations, 1280x800) ===");
    let mut font_atlas = FontAtlas::new();
    let mut glyph_scratch = Vec::with_capacity(4096);
    match benchmark_target("uranium://bench-100k", iters, &mut font_atlas, &mut glyph_scratch) {
        Ok(()) => 0,
        Err(code) => code,
    }
}

pub fn run_bench_1m(args: &[String]) -> i32 {
    let iters: usize = args
        .windows(2)
        .find(|w| w[0] == "--iters")
        .and_then(|w| w[1].parse().ok())
        .unwrap_or(2)
        .max(1);

    println!("=== Uranium-238 ~1,000,000 Diverse DOM Node Benchmark ({iters} iterations, 1280x800) ===");
    let mut font_atlas = FontAtlas::new();
    let mut glyph_scratch = Vec::with_capacity(4096);
    match benchmark_target("uranium://bench-1m", iters, &mut font_atlas, &mut glyph_scratch) {
        Ok(()) => 0,
        Err(code) => code,
    }
}

fn benchmark_target(
    url: &str,
    iters: usize,
    font_atlas: &mut FontAtlas,
    glyph_scratch: &mut Vec<GlyphQuad>,
) -> Result<(), i32> {
    let fetched = match net::fetch_url(url) {
        Ok(res) => res,
        Err(e) => {
            eprintln!("[ERROR] Failed to fetch {url}: {e}");
            return Err(1);
        }
    };
    let css_hrefs = PageDocument::extract_external_stylesheets(&fetched.html);
    let extra_css = net::fetch_external_stylesheets(&fetched.url, &css_hrefs);
    let measurer: Arc<dyn TextMeasurer> = font_atlas.text_measurer();

    let mut total_sum_us = 0u64;
    let mut total_min_us = u64::MAX;
    let mut html_sum_us = 0u64;
    let mut css_sum_us = 0u64;
    let mut style_sum_us = 0u64;
    let mut layout_sum_us = 0u64;
    let mut dl_sum_us = 0u64;
    let mut relayout_sum_us = 0u64;
    let mut last_doc = None;

    for _ in 0..iters {
        let mut doc = if extra_css.is_empty() {
            PageDocument::render_page_with_measurer(
                &fetched.html,
                1280.0,
                800.0,
                Some(Arc::clone(&measurer)),
            )
        } else {
            let mut d = PageDocument::render_page(&fetched.html, &extra_css, 1280.0, 800.0);
            d.set_text_measurer(Some(Arc::clone(&measurer)));
            d.relayout(1280.0, 800.0);
            d
        };
        let m = doc.metrics().clone();
        total_sum_us += m.total_us;
        total_min_us = total_min_us.min(m.total_us);
        html_sum_us += m.html_parse_us;
        css_sum_us += m.css_parse_us;
        style_sum_us += m.style_us;
        layout_sum_us += m.layout_us;
        dl_sum_us += m.display_list_us;

        let r_start = Instant::now();
        doc.relayout(1024.0, 768.0);
        relayout_sum_us += r_start.elapsed().as_micros() as u64;
        doc.relayout(1280.0, 800.0);

        last_doc = Some(doc);
    }

    if let Some(mut doc) = last_doc {
        let m = doc.metrics().clone();
        let cull_start = Instant::now();
        let culled_cmds = doc.display_list_for_viewport(0.0, 1280.0, 800.0);
        let cull_us = cull_start.elapsed().as_micros() as u64;

        let full_shaping_summary = if doc.display_list().len() <= 200_000 {
            prewarm_text_commands(doc.display_list(), font_atlas);
            let (full_us, full_quads) =
                shape_text_commands(doc.display_list(), font_atlas, glyph_scratch);
            format!("{full_us} us ({full_quads} quads)")
        } else {
            prewarm_text_commands(&culled_cmds, font_atlas);
            "skipped (>200k cmds)".to_string()
        };

        let (culled_glyph_us, culled_quads) =
            shape_text_commands(&culled_cmds, font_atlas, glyph_scratch);

        let hover_start = Instant::now();
        let _ = doc.hover_state_at(160.0, 120.0, 0.0);
        let hover_us = hover_start.elapsed().as_micros() as u64;

        let div = iters as f64;
        println!(
            "\n[Page] {} ({} bytes, fetch: {} us, {} iters)\n\
             Title       : {}\n\
             DOM / Boxes : {} nodes, {} layout boxes, {} display commands, content_height={:.1}px\n\
             Avg Engine  : {:.1} us (min {} us | HTML {:.1} us | CSS {:.1} us | Style {:.1} us | Layout {:.1} us | DL {:.1} us)\n\
             Avg Relayout: {:.1} us | Glyph Shaping (full): {}\n\
             VP Culled   : {} cmds ({} us) | Culled Shaping: {} us ({} quads) | Incr Hover: {} us",
            fetched.url,
            fetched.bytes,
            fetched.fetch_us,
            iters,
            doc.title(),
            m.dom_nodes,
            m.layout_boxes,
            m.display_commands,
            doc.content_height(),
            total_sum_us as f64 / div,
            total_min_us,
            html_sum_us as f64 / div,
            css_sum_us as f64 / div,
            style_sum_us as f64 / div,
            layout_sum_us as f64 / div,
            dl_sum_us as f64 / div,
            relayout_sum_us as f64 / div,
            full_shaping_summary,
            culled_cmds.len(),
            cull_us,
            culled_glyph_us,
            culled_quads,
            hover_us,
        );
    }

    Ok(())
}

fn prewarm_text_commands(cmds: &[DisplayCommand], font_atlas: &mut FontAtlas) {
    for cmd in cmds {
        if let DisplayCommand::Text {
            text,
            font_size,
            bold,
            ..
        } = cmd
        {
            font_atlas.prewarm_text_run(text, *font_size, *bold, 1.0);
        }
    }
}

fn shape_text_commands(
    cmds: &[DisplayCommand],
    font_atlas: &mut FontAtlas,
    glyph_scratch: &mut Vec<GlyphQuad>,
) -> (u64, usize) {
    let start = Instant::now();
    glyph_scratch.clear();
    for cmd in cmds {
        if let DisplayCommand::Text {
            rect,
            text,
            font_size,
            bold,
            ..
        } = cmd
        {
            font_atlas.layout_text_run(
                text,
                [rect.x, rect.y],
                *font_size,
                *bold,
                1.0,
                glyph_scratch,
            );
        }
    }
    (start.elapsed().as_micros() as u64, glyph_scratch.len())
}

pub fn run_dump_layout(raw_url: &str) -> i32 {
    let normalized = net::normalize_url(raw_url);
    let (url, html, fetch_us, bytes) = if normalized.eq_ignore_ascii_case("uranium://bookmarks") {
        let store = BrowserStorage::open_default();
        let html = store.render_bookmarks_html();
        let len = html.len();
        (normalized, html, 0, len)
    } else if normalized.eq_ignore_ascii_case("uranium://history") {
        let store = BrowserStorage::open_default();
        let html = store.render_history_html();
        let len = html.len();
        (normalized, html, 0, len)
    } else if normalized.eq_ignore_ascii_case("uranium://downloads") {
        let store = BrowserStorage::open_default();
        let html = store.render_downloads_html();
        let len = html.len();
        (normalized, html, 0, len)
    } else if normalized.eq_ignore_ascii_case("uranium://storage") {
        let store = BrowserStorage::open_default();
        let html = store.render_storage_html();
        let len = html.len();
        (normalized, html, 0, len)
    } else {
        match net::fetch_url(&normalized) {
            Ok(res) => (res.url, res.html, res.fetch_us, res.bytes),
            Err(e) => {
                eprintln!("Failed to fetch {raw_url}: {e}");
                return 1;
            }
        }
    };

    let base_href = net::validated_base_href(&url, &html);
    let base_ref = base_href.as_deref().unwrap_or(&url);
    let (extra_css, _) = net::fetch_page_stylesheets_logged(0, &url, base_ref, &html, None);
    let script_srcs = PageDocument::extract_external_scripts(&html);
    let (external_scripts, _script_logs) = if script_srcs.is_empty() {
        (HashMap::new(), Vec::new())
    } else {
        net::fetch_external_scripts_with_base_logged(0, &url, base_ref, &script_srcs, None)
    };
    let mut doc = PageDocument::render_page_with_resources_for_url(
        &html,
        &extra_css,
        &url,
        &external_scripts,
        1280.0,
        800.0,
        HashMap::new(),
        HashMap::new(),
        None,
    );
    for _ in 0..8 {
        let pending = doc.take_pending_js_fetches();
        if pending.is_empty() {
            break;
        }
        for req in pending {
            let req_id = req.request_id;
            let (resp, _log) = net::execute_js_fetch(0, &url, &req, None);
            let _ = doc.complete_js_fetch(req_id, resp);
        }
    }
    let m = doc.metrics();

    println!("URL: {url}");
    println!("Title: {}", doc.title());
    println!("Fetch: {fetch_us} us ({bytes} bytes)");
    println!(
        "Metrics: html={}us css={}us style={}us layout={}us dl={}us total={}us | dom_nodes={} layout_boxes={} display_commands={}",
        m.html_parse_us,
        m.css_parse_us,
        m.style_us,
        m.layout_us,
        m.display_list_us,
        m.total_us,
        m.dom_nodes,
        m.layout_boxes,
        m.display_commands
    );
    println!("ContentHeight: {:.1}", doc.content_height());
    println!("--- DisplayList ({}) ---", doc.display_list().len());
    for (idx, cmd) in doc.display_list().iter().enumerate() {
        println!("[{idx:04}] {cmd:?}");
    }
    0
}
