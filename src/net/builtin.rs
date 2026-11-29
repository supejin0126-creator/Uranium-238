use std::sync::OnceLock;

use image::ImageEncoder;

use super::url::escape_html;

#[path = "js_bench.rs"]
mod js_bench;

static EMBEDDED_LOGO_PNG: OnceLock<Vec<u8>> = OnceLock::new();

/// Render a friendly HTML error page when a navigation fails.
pub fn render_error_page(url: &str, error: &str) -> String {
    let safe_url = escape_html(url);
    let safe_err = escape_html(error);
    format!(
        r#"<!DOCTYPE html>
<html>
<head>
  <title>Load Error - Uranium-238</title>
  <style>
    body {{ background-color: #0f172a; color: #e2e8f0; margin: 0; padding: 32px; font-size: 15px; }}
    .card {{ background-color: #1e293b; border: 1px solid #ef4444; border-radius: 10px; padding: 24px; max-width: 760px; }}
    h1 {{ color: #f87171; font-size: 24px; margin: 0 0 12px 0; }}
    .url {{ color: #93c5fd; font-size: 13px; margin-bottom: 14px; }}
    .msg {{ background-color: #0f172a; padding: 14px; border-radius: 6px; color: #fca5a5; margin-bottom: 18px; }}
    .nav {{ display: flex; gap: 12px; }}
    a {{ color: #38bdf8; background-color: #0c4a6e; padding: 8px 14px; border-radius: 6px; }}
  </style>
</head>
<body>
  <div class="card">
    <h1>페이지를 불러올 수 없습니다 (Navigation Failed)</h1>
    <div class="url">{safe_url}</div>
    <div class="msg">{safe_err}</div>
    <div class="nav">
      <a href="uranium://welcome">홈으로 (Welcome)</a>
      <a href="uranium://bench">벤치마크 (Bench)</a>
      <a href="uranium://arch">아키텍처 (Arch)</a>
    </div>
  </div>
</body>
</html>"#
    )
}

pub(super) fn embedded_logo_png_bytes() -> &'static [u8] {
    EMBEDDED_LOGO_PNG
        .get_or_init(|| {
            let size = 64u32;
            let mut rgba = vec![0u8; (size * size * 4) as usize];
            for y in 0..size {
                for x in 0..size {
                    let fx = x as f32 / (size - 1) as f32;
                    let fy = y as f32 / (size - 1) as f32;
                    let dx = (x as f32 - 31.5).abs() - 22.0;
                    let dy = (y as f32 - 31.5).abs() - 22.0;
                    let dist = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - 8.0;

                    let idx = ((y * size + x) * 4) as usize;
                    if dist <= 0.0 {
                        // Blue-to-cyan gradient badge with a bright lightning bolt motif
                        let in_bolt = (fx > 0.36
                            && fx < 0.62
                            && fy > 0.16
                            && fy < 0.54
                            && (fx + fy * 0.45) < 0.78)
                            || (fx > 0.38
                                && fx < 0.66
                                && (0.46..0.84).contains(&fy)
                                && (fx + fy * 0.45) > 0.72);
                        if in_bolt {
                            rgba[idx] = 250;
                            rgba[idx + 1] = 250;
                            rgba[idx + 2] = 255;
                            rgba[idx + 3] = 255;
                        } else {
                            rgba[idx] = (29.0 + fx * 27.0) as u8;
                            rgba[idx + 1] = (78.0 + fy * 111.0) as u8;
                            rgba[idx + 2] = (216.0 + fx * 32.0) as u8;
                            rgba[idx + 3] = 255;
                        }
                    }
                }
            }
            let mut out = Vec::new();
            let encoder = image::codecs::png::PngEncoder::new(&mut out);
            let _ = encoder.write_image(&rgba, size, size, image::ExtendedColorType::Rgba8);
            out
        })
        .as_slice()
}

pub(super) fn builtin_resource(page: &str) -> Option<(String, &'static str)> {
    let no_frag = page.split('#').next().unwrap_or(page);
    let (path_raw, _) = no_frag.split_once('?').unwrap_or((no_frag, ""));
    let key = path_raw.trim_end_matches('/');
    super::async_lab::async_lab_resource(key)
}

pub(super) fn builtin_page(page: &str) -> Option<String> {
    let no_frag = page.split('#').next().unwrap_or(page);
    let (path_raw, query_raw) = no_frag.split_once('?').unwrap_or((no_frag, ""));
    let key = path_raw.trim_end_matches('/');
    if let Some((body, _)) = super::async_lab::async_lab_resource(key) {
        return Some(body);
    }
    match key {
        "welcome" | "" => Some(super::portal::BUILTIN_WELCOME_HTML.to_string()),
        "bench" => Some(build_bench_html()),
        "bench-100k" => Some(super::bench100k::build_bench_100k_html()),
        "bench-1m" => Some(super::bench1m::build_bench_1m_html()),
        "arch" => Some(BUILTIN_ARCH_HTML.to_string()),
        "lab" => Some(super::lab::BUILTIN_LAB_HTML.to_string()),
        "js-lab" => Some(super::js_lab::BUILTIN_JS_LAB_HTML.to_string()),
        "js-bench" => Some(js_bench::build_js_bench_html()),
        "motion-lab" => Some(super::motion_lab::BUILTIN_MOTION_LAB_HTML.to_string()),
        "search" => Some(super::portal::build_search_html(query_raw)),
        _ => None,
    }
}

fn build_bench_html() -> String {
    let mut cards = String::with_capacity(12 * 1024);
    for i in 1..=48 {
        let accent = match i % 4 {
            0 => "#2563eb",
            1 => "#059669",
            2 => "#7c3aed",
            _ => "#d97706",
        };
        cards.push_str(&format!(
            r#"<div class="bench-row">
  <span class="pill" style="background-color: {accent};">ITEM #{i:02}</span>
  <span class="label">아레나 노드 &amp; Flexbox 스트레스 테스트 항목 {i} — Fast UTF-8 &amp; 한글/English Glyph Packing</span>
  <a class="row-link" href="uranium://arch">세부 구조 보기</a>
</div>
"#
        ));
    }

    format!(
        r#"<!DOCTYPE html>
<html>
<head>
  <title>Uranium-238 Benchmark — 마이크로초 파이프라인 스트레스 테스트</title>
  <style>
    :root {{ --bg: #0b1120; --surface: #111c33; --border: #1e293b; }}
    body {{ background-color: var(--bg); color: #e2e8f0; margin: 0; padding: 24px; font-size: 14px; }}
    .header {{ background-color: var(--surface); border: 1px solid #10b981; border-radius: 10px; padding: 20px; margin-bottom: 18px; }}
    h1 {{ color: #34d399; font-size: 24px; margin: 0 0 8px 0; }}
    .nav {{ display: flex; gap: 12px; margin-top: 12px; }}
    a {{ color: #38bdf8; background-color: #1e293b; padding: 7px 14px; border-radius: 6px; font-weight: bold; }}
    a:hover {{ background-color: #2563eb; color: #ffffff; }}
    .bench-row {{
      display: flex;
      justify-content: space-between;
      align-items: center;
      gap: 12px;
      background-color: var(--surface);
      border: 1px solid var(--border);
      border-radius: 8px;
      padding: 10px 14px;
      margin-bottom: 8px;
    }}
    .bench-row:hover {{ border: 1px solid #38bdf8; }}
    .pill {{ color: #ffffff; padding: 3px 9px; border-radius: 5px; font-size: 12px; font-weight: bold; }}
    .label {{ color: #cbd5e1; font-size: 14px; }}
    .row-link {{ color: #93c5fd; background-color: #0f172a; padding: 4px 10px; border-radius: 5px; font-size: 12px; }}
  </style>
</head>
<body>
  <div class="header">
    <h1>Uranium-238 Benchmark Suite (48 Structured Rows / 240+ DOM Nodes)</h1>
    <p>하단 상태바의 HTML / CSS / Style / Layout / DisplayList / GPU 마이크로초(us) 계측 수치를 확인하세요.</p>
    <div class="nav">
      <a href="uranium://welcome">홈으로 (Welcome)</a>
      <a href="uranium://arch">아키텍처 (Architecture)</a>
    </div>
  </div>
  {cards}
</body>
</html>"#
    )
}

const BUILTIN_ARCH_HTML: &str = r#"<!DOCTYPE html>
<html>
<head>
  <title>Uranium-238 Architecture — 엔진 &amp; GPU 파이프라인</title>
  <style>
    :root { --bg: #0b1120; --surface: #111c33; --border: #334155; --accent: #c4b5fd; }
    body { background-color: var(--bg); color: #e2e8f0; margin: 0; padding: 28px; font-size: 15px; }
    .top { background-color: var(--surface); border: 1px solid #8b5cf6; border-radius: 12px; padding: 22px; margin-bottom: 18px; }
    .top-head { display: flex; align-items: center; gap: 14px; margin-bottom: 8px; }
    h1 { color: var(--accent); font-size: 25px; margin: 0; }
    .nav { display: flex; gap: 12px; margin-top: 12px; }
    a { color: #ffffff; background-color: #6d28d9; padding: 8px 14px; border-radius: 7px; font-weight: bold; }
    a:hover { background-color: #7c3aed; }
    table { width: 100%; background-color: var(--surface); border: 1px solid var(--border); border-radius: 10px; margin-bottom: 14px; }
    th { background-color: #1e293b; color: #f8fafc; padding: 10px 14px; font-weight: bold; }
    td { padding: 10px 14px; border-top: 1px solid #1e293b; color: #cbd5e1; font-size: 14px; }
  </style>
</head>
<body>
  <div class="top">
    <div class="top-head">
      <img src="uranium://logo.png" width="44" height="44" alt="Uranium-238" />
      <h1>Uranium-238 7-Stage Pipeline Architecture</h1>
    </div>
    <p>모든 단계가 단일 바이너리 안에서 Zero-Copy / Arena / GPU Instancing / Async Worker Pool 철학으로 동작합니다.</p>
    <div class="nav">
      <a href="uranium://welcome">홈으로 (Welcome)</a>
      <a href="uranium://bench">벤치마크 (Benchmark)</a>
      <a href="uranium://bookmarks">북마크</a>
    </div>
  </div>

  <table>
    <thead>
      <tr><th>Stage</th><th>Module</th><th>Responsibility</th></tr>
    </thead>
    <tbody>
      <tr><td>Stage 1 · Network Pool</td><td>src/net/</td><td>uranium://, file://, gzip HTTP/S, NetWorkerPool 병렬 CSS/이미지 로딩</td></tr>
      <tr><td>Stage 2 · HTML5 &amp; Arena DOM</td><td>src/engine/html.rs, arena.rs, dom.rs</td><td>단일 패스 HTML5 토크나이저, 연속 Vec 아레나 DOM, 깊이 제한</td></tr>
      <tr><td>Stage 3 · CSS3 &amp; Cascade</td><td>src/engine/css/, style/</td><td>CSS --var 변수, @media 뷰포트 평가, :hover/:focus, 명시도 캐스케이드</td></tr>
      <tr><td>Stage 4 · Layout Engine</td><td>src/engine/layout/</td><td>Block, Inline(한글 줄바꿈), Flex, Table, Relative/Absolute/Fixed, Form</td></tr>
      <tr><td>Stage 5 · DisplayList &amp; Font</td><td>src/engine/display_list.rs, src/font.rs</td><td>DisplayCommand, PushFixed/PopFixed, fontdue R8 행 단위 더티 아틀라스</td></tr>
      <tr><td>Stage 6 · GPU &amp; Shell</td><td>src/gpu/, src/shell/, src/storage/</td><td>wgpu SDF+이미지 텍스처 배칭, 멀티탭, Ctrl+F, 드래그 복사, 영속 북마크</td></tr>
    </tbody>
  </table>
</body>
</html>"#;
