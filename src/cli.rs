use std::time::Instant;

use twfwb::engine::{DisplayCommand, PageDocument};
use twfwb::font::{FontAtlas, GlyphQuad};
use twfwb::net;
use twfwb::storage::BrowserStorage;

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
            ("twfwb://welcome", custom_iters.unwrap_or(50)),
            ("twfwb://bench", custom_iters.unwrap_or(50)),
            ("twfwb://arch", custom_iters.unwrap_or(50)),
            ("twfwb://bench-100k", custom_iters.unwrap_or(5)),
        ],
    };

    println!("=== tWFWB Headless Engine Benchmark (1280x800) ===");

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

    println!("=== tWFWB ~100,000 Diverse DOM Node Benchmark ({iters} iterations, 1280x800) ===");
    let mut font_atlas = FontAtlas::new();
    let mut glyph_scratch = Vec::with_capacity(4096);
    match benchmark_target("twfwb://bench-100k", iters, &mut font_atlas, &mut glyph_scratch) {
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
        let mut doc = PageDocument::render_page(&fetched.html, &extra_css, 1280.0, 800.0);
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

    if let Some(doc) = last_doc {
        let m = doc.metrics();
        let glyph_start = Instant::now();
        glyph_scratch.clear();
        for cmd in doc.display_list() {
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
        let glyph_us = glyph_start.elapsed().as_micros() as u64;

        let div = iters as f64;
        println!(
            "\n[Page] {} ({} bytes, fetch: {} us, {} iters)\n\
             Title       : {}\n\
             DOM / Boxes : {} nodes, {} layout boxes, {} display commands, content_height={:.1}px\n\
             Avg Engine  : {:.1} us (min {} us | HTML {:.1} us | CSS {:.1} us | Style {:.1} us | Layout {:.1} us | DL {:.1} us)\n\
             Avg Relayout: {:.1} us | Glyph Shaping (warm/cold): {} us ({} quads)",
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
            glyph_us,
            glyph_scratch.len(),
        );
    }

    Ok(())
}

pub fn run_dump_layout(raw_url: &str) -> i32 {
    let normalized = net::normalize_url(raw_url);
    let (url, html, fetch_us, bytes) = if normalized.eq_ignore_ascii_case("twfwb://bookmarks") {
        let store = BrowserStorage::open_default();
        let html = store.render_bookmarks_html();
        let len = html.len();
        (normalized, html, 0, len)
    } else if normalized.eq_ignore_ascii_case("twfwb://history") {
        let store = BrowserStorage::open_default();
        let html = store.render_history_html();
        let len = html.len();
        (normalized, html, 0, len)
    } else if normalized.eq_ignore_ascii_case("twfwb://downloads") {
        let store = BrowserStorage::open_default();
        let html = store.render_downloads_html();
        let len = html.len();
        (normalized, html, 0, len)
    } else if normalized.eq_ignore_ascii_case("twfwb://storage") {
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

    let css_hrefs = PageDocument::extract_external_stylesheets(&html);
    let extra_css = net::fetch_external_stylesheets(&url, &css_hrefs);
    let doc = PageDocument::render_page(&html, &extra_css, 1280.0, 800.0);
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
