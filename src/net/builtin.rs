use std::sync::OnceLock;

use image::ImageEncoder;

use super::url::{escape_html, percent_decode_form};

static EMBEDDED_LOGO_PNG: OnceLock<Vec<u8>> = OnceLock::new();

/// Render a friendly HTML error page when a navigation fails.
pub fn render_error_page(url: &str, error: &str) -> String {
    let safe_url = escape_html(url);
    let safe_err = escape_html(error);
    format!(
        r#"<!DOCTYPE html>
<html>
<head>
  <title>Load Error - tWFWB</title>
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
      <a href="twfwb://welcome">홈으로 (Welcome)</a>
      <a href="twfwb://bench">벤치마크 (Bench)</a>
      <a href="twfwb://arch">아키텍처 (Arch)</a>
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
        "welcome" | "" => Some(BUILTIN_WELCOME_HTML.to_string()),
        "bench" => Some(build_bench_html()),
        "bench-100k" => Some(super::bench100k::build_bench_100k_html()),
        "bench-1m" => Some(super::bench1m::build_bench_1m_html()),
        "arch" => Some(BUILTIN_ARCH_HTML.to_string()),
        "lab" => Some(super::lab::BUILTIN_LAB_HTML.to_string()),
        "js-lab" => Some(super::js_lab::BUILTIN_JS_LAB_HTML.to_string()),
        "motion-lab" => Some(super::motion_lab::BUILTIN_MOTION_LAB_HTML.to_string()),
        "search" => Some(build_search_html(query_raw)),
        _ => None,
    }
}

fn build_search_html(query: &str) -> String {
    let mut term = String::new();
    let mut echoed_params: Vec<(String, String)> = Vec::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        if let Some((k, v)) = pair.split_once('=') {
            let dk = percent_decode_form(k);
            let dv = percent_decode_form(v);
            if k == "q" && term.is_empty() {
                term = dv.clone();
            }
            if !dk.is_empty() {
                echoed_params.push((dk, dv));
            }
        }
    }
    let safe_term = escape_html(term.trim());
    let query_echo_html = if echoed_params.is_empty() {
        String::new()
    } else {
        let mut pills = String::new();
        for (k, v) in &echoed_params {
            pills.push_str(&format!(
                "<span class=\"param\">{}={}</span> ",
                escape_html(k),
                escape_html(v)
            ));
        }
        format!("<div class=\"params\">Submitted Query Params: {pills}</div>")
    };
    let catalog = [
        (
            "twfwb://welcome",
            "tWFWB 홈 (Welcome)",
            "Arena DOM, Flexbox, GPU SDF, Form, Table, Image",
        ),
        (
            "twfwb://lab",
            "tWFWB Modern CSS Lab",
            "CSS Grid, calc(), linear-gradient, box-shadow, inline SVG, inner scroll, checkbox/radio/select",
        ),
        (
            "twfwb://js-lab",
            "tWFWB JavaScript Engine Lab",
            "Custom Rust JS VM, DOM/Event bindings, reactive counter, Todo app, localStorage & Console REPL",
        ),
        (
            "twfwb://async-lab",
            "tWFWB Async JS Lab",
            "Promise, async/await, fetch(), setTimeout/setInterval, requestAnimationFrame & <script src>",
        ),
        (
            "twfwb://motion-lab",
            "tWFWB Motion Lab",
            "CSS transform, transition, @keyframes, position: sticky & 60fps GPU compositor",
        ),
        (
            "twfwb://bench",
            "tWFWB Benchmark Suite",
            "48 rows stress test, microsecond layout & flex timing",
        ),
        (
            "twfwb://bench-100k",
            "tWFWB 100k DOM Stress Benchmark",
            "~100,000 mixed HTML/CSS nodes (Grid, Table, SVG, Scroll, Forms)",
        ),
        (
            "twfwb://bench-1m",
            "tWFWB 1M DOM Stress Benchmark",
            "~1,000,000 mixed HTML/CSS nodes (Parallel Engine + Viewport Culling)",
        ),
        (
            "twfwb://arch",
            "tWFWB Architecture",
            "7-stage pipeline, CSS custom properties, fixed positioning, fontdue",
        ),
        (
            "twfwb://bookmarks",
            "Saved Bookmarks (북마크)",
            "Persistent Ctrl+D bookmarks table",
        ),
        (
            "twfwb://history",
            "Browsing History (방문 기록)",
            "Persistent visited URLs history table",
        ),
        (
            "twfwb://downloads",
            "Downloads Manager (다운로드)",
            "Saved downloaded files & status (Ctrl+J)",
        ),
        (
            "twfwb://storage",
            "Web Storage (localStorage)",
            "Origin-scoped persisted localStorage keys",
        ),
    ];
    let lower_term = term.trim().to_ascii_lowercase();
    let mut rows = String::new();
    for (url, title, desc) in catalog {
        if lower_term.is_empty()
            || url.to_ascii_lowercase().contains(&lower_term)
            || title.to_ascii_lowercase().contains(&lower_term)
            || desc.to_ascii_lowercase().contains(&lower_term)
        {
            rows.push_str(&format!(
                "<tr><td><a href=\"{url}\">{title}</a></td><td>{desc}</td></tr>\n"
            ));
        }
    }
    if rows.is_empty() {
        rows.push_str(&format!(
            "<tr><td colspan=\"2\">'{safe_term}'에 대한 내장 검색 결과가 없습니다. <a href=\"twfwb://welcome\">홈으로 돌아가기</a></td></tr>"
        ));
    }

    format!(
        r#"<!DOCTYPE html>
<html>
<head>
  <title>tWFWB Search — {safe_term}</title>
  <style>
    :root {{ --bg: #0b1120; --card: #111c33; --border: #334155; --accent: #38bdf8; }}
    body {{ background-color: var(--bg); color: #e2e8f0; margin: 0; padding: 28px; font-size: 14px; }}
    .card {{ background-color: var(--card); border: 1px solid var(--accent); border-radius: 12px; padding: 20px; margin-bottom: 18px; }}
    h1 {{ color: var(--accent); font-size: 22px; margin: 0 0 10px 0; }}
    form {{ display: flex; gap: 10px; }}
    input {{ background-color: #0f172a; color: #f8fafc; border: 1px solid var(--border); border-radius: 6px; padding: 8px 12px; width: 320px; }}
    button {{ background-color: #2563eb; color: #ffffff; border: 0; border-radius: 6px; padding: 8px 16px; font-weight: bold; }}
    .params {{ margin-top: 12px; color: #94a3b8; font-size: 12px; }}
    .param {{ background-color: #0f172a; border: 1px solid var(--border); border-radius: 5px; padding: 3px 8px; color: #93c5fd; }}
    table {{ width: 100%; background-color: var(--card); border: 1px solid var(--border); border-radius: 8px; }}
    th {{ background-color: #1e293b; padding: 10px 12px; color: #f8fafc; }}
    td {{ padding: 10px 12px; border-top: 1px solid #1e293b; color: #cbd5e1; }}
    td a {{ color: var(--accent); font-weight: bold; }}
  </style>
</head>
<body>
  <div class="card">
    <h1>내장 검색 결과 (Search: "{safe_term}")</h1>
    <form action="twfwb://search" method="GET">
      <input type="text" name="q" value="{safe_term}" placeholder="검색어 입력..." />
      <button type="submit">다시 검색 (Search)</button>
      <a href="twfwb://welcome">홈으로</a>
    </form>
    {query_echo_html}
  </div>
  <table>
    <thead><tr><th>페이지</th><th>설명</th></tr></thead>
    <tbody>{rows}</tbody>
  </table>
</body>
</html>"#
    )
}

const BUILTIN_WELCOME_HTML: &str = r#"<!DOCTYPE html>
<html>
<head>
  <title>tWFWB — 세계에서 가장 빠른 웹 브라우저</title>
  <style>
    :root {
      --bg: #0b1120;
      --surface: #111c33;
      --border: #334155;
      --primary: #2563eb;
      --accent: #38bdf8;
      --text-main: #f8fafc;
      --text-muted: #94a3b8;
    }
    body {
      background-color: var(--bg);
      color: #e2e8f0;
      margin: 0;
      padding: 28px;
      font-size: 15px;
    }
    .fixed-pill {
      position: fixed;
      top: 14px;
      right: 22px;
      background-color: #0f172a;
      border: 1px solid var(--accent);
      border-radius: 8px;
      padding: 6px 12px;
      font-size: 12px;
      color: var(--accent);
      z-index: 20;
    }
    .hero {
      background-color: var(--surface);
      border: 1px solid var(--primary);
      border-radius: 12px;
      padding: 24px;
      margin-bottom: 20px;
    }
    .hero-top {
      display: flex;
      align-items: center;
      gap: 16px;
      margin-bottom: 12px;
    }
    .badge-row {
      display: flex;
      gap: 10px;
      margin-bottom: 8px;
    }
    .badge {
      background-color: #1d4ed8;
      color: #eff6ff;
      padding: 4px 10px;
      border-radius: 6px;
      font-size: 12px;
      font-weight: bold;
    }
    .badge-green {
      background-color: #047857;
      color: #ecfdf5;
      padding: 4px 10px;
      border-radius: 6px;
      font-size: 12px;
      font-weight: bold;
    }
    h1 {
      color: var(--text-main);
      font-size: 26px;
      font-weight: bold;
      margin: 0;
    }
    .subtitle {
      color: var(--text-muted);
      font-size: 15px;
      margin: 0 0 16px 0;
    }
    .search-form {
      display: flex;
      gap: 10px;
      align-items: center;
      margin-bottom: 16px;
    }
    .search-input {
      background-color: #0f172a;
      color: #f8fafc;
      border: 1px solid var(--border);
      border-radius: 7px;
      padding: 8px 12px;
      width: 340px;
      font-size: 14px;
    }
    .search-btn {
      background-color: #059669;
      color: #ffffff;
      border: 0;
      border-radius: 7px;
      padding: 9px 16px;
      font-size: 14px;
      font-weight: bold;
    }
    .search-btn:hover {
      background-color: #10b981;
    }
    .nav {
      display: flex;
      flex-wrap: wrap;
      gap: 12px;
    }
    .btn {
      background-color: var(--primary);
      color: #ffffff;
      padding: 9px 16px;
      border-radius: 8px;
      font-size: 14px;
      font-weight: bold;
    }
    .btn:hover {
      background-color: #3b82f6;
    }
    .btn-secondary {
      background-color: #1e293b;
      color: var(--accent);
      border: 1px solid var(--accent);
      padding: 9px 16px;
      border-radius: 8px;
      font-size: 14px;
      font-weight: bold;
    }
    .btn-secondary:hover {
      background-color: #0c4a6e;
    }
    .grid {
      display: flex;
      gap: 16px;
      margin-bottom: 20px;
    }
    .card {
      background-color: var(--surface);
      border: 1px solid var(--border);
      border-radius: 10px;
      padding: 18px;
      width: 32%;
    }
    .card:hover {
      border: 1px solid var(--accent);
    }
    .card-title {
      color: var(--accent);
      font-size: 17px;
      font-weight: bold;
      margin: 0 0 8px 0;
    }
    .card-body {
      color: #cbd5e1;
      font-size: 14px;
      margin: 0;
    }
    table {
      width: 100%;
      background-color: var(--surface);
      border: 1px solid var(--border);
      border-radius: 10px;
      margin-bottom: 18px;
    }
    th {
      background-color: #1e293b;
      color: #f8fafc;
      padding: 10px 14px;
      font-size: 13px;
      font-weight: bold;
    }
    td {
      padding: 9px 14px;
      border-top: 1px solid #1e293b;
      color: #cbd5e1;
      font-size: 13px;
    }
    .footer {
      background-color: #0f172a;
      border: 1px solid #1e293b;
      border-radius: 8px;
      padding: 14px 18px;
      color: var(--text-muted);
      font-size: 13px;
    }
  </style>
</head>
<body>
  <div class="fixed-pill">Phase 2 Active · Ctrl+F 검색 · Ctrl+D 북마크</div>
  <div class="hero">
    <div class="hero-top">
      <img src="twfwb://logo.png" width="52" height="52" alt="tWFWB Logo" />
      <div>
        <div class="badge-row">
          <span class="badge">RUST + WGPU</span>
          <span class="badge-green">CSS VARS + TABLE + IMG</span>
          <span class="badge">NON-BLOCKING NET</span>
        </div>
        <h1>tWFWB — 세계에서 가장 빠른 웹 브라우저 (The World Fastest Web Browser)</h1>
      </div>
    </div>
    <p class="subtitle">
      외부 렌더링 엔진(Chromium/WebKit) 없이 Rust로 직접 설계한 아레나 DOM, CSS 변수·미디어 쿼리·테이블·위치 지정 레이아웃,
      이미지 GPU 텍스처, 그리고 실시간 :hover / Ctrl+F / 드래그 선택 / 폼 입력을 지금 바로 체험하세요.
    </p>
    <form class="search-form" action="twfwb://search" method="GET">
      <input class="search-input" type="text" name="q" placeholder="내장 페이지 검색 (예: bench, arch, bookmarks)..." />
      <button class="search-btn" type="submit">검색 (Search)</button>
    </form>
    <div class="nav">
      <a class="btn" href="twfwb://bench">성능 벤치마크 페이지 (Benchmark)</a>
      <a class="btn-secondary" href="twfwb://bench-100k">100k DOM 스트레스 (100k Nodes)</a>
      <a class="btn-secondary" href="twfwb://lab">Modern CSS 랩 (Grid/SVG/Forms)</a>
      <a class="btn-secondary" href="twfwb://js-lab">JS 엔진 랩 (JS Lab)</a>
      <a class="btn-secondary" href="twfwb://async-lab">비동기 JS 랩 (Async Lab)</a>
      <a class="btn-secondary" href="twfwb://motion-lab">모션 랩 (Motion Lab)</a>
      <a class="btn-secondary" href="twfwb://arch">엔진 아키텍처 (Architecture)</a>
      <a class="btn-secondary" href="twfwb://bookmarks">★ 북마크 (Bookmarks)</a>
      <a class="btn-secondary" href="twfwb://history">방문 기록 (History)</a>
      <a class="btn-secondary" href="https://example.com">Live HTTPS 테스트 (example.com)</a>
    </div>
  </div>

  <div class="grid">
    <div class="card">
      <div class="card-title">1. 연속 메모리 Arena DOM</div>
      <p class="card-body">
        포인터 체이싱과 힙 할당 오버헤드를 없앤 연속 Vec 아레나 구조로 수천 개 노드를 마이크로초 단위로 구축합니다.
      </p>
    </div>
    <div class="card">
      <div class="card-title">2. Block, Flex &amp; Table 레이아웃</div>
      <p class="card-body">
        UTF-8/한글 줄바꿈, CSS --var, @media, position: relative/absolute/fixed, table 다단 배치를 지원합니다.
      </p>
    </div>
    <div class="card">
      <div class="card-title">3. GPU 인스턴스 &amp; 이미지 파이프라인</div>
      <p class="card-body">
        SDF 라운드 사각형, R8 글리프 아틀라스, RGBA 이미지 텍스처 캐시, 비동기 네트워크 스레드 풀로 매끄럽게 동작합니다.
      </p>
    </div>
  </div>

  <table>
    <thead>
      <tr><th>기능 (Feature)</th><th>단축키 / 스킴</th><th>상태</th></tr>
    </thead>
    <tbody>
      <tr><td>페이지 내 찾기 (Find-in-Page)</td><td>Ctrl+F / Enter / Esc</td><td>Active</td></tr>
      <tr><td>텍스트 드래그 선택 &amp; 복사</td><td>마우스 드래그 + Ctrl+C / Ctrl+V</td><td>Active</td></tr>
      <tr><td>북마크 &amp; 방문 기록 저장</td><td>Ctrl+D / ★ / twfwb://bookmarks / twfwb://history</td><td>Persistent</td></tr>
    </tbody>
  </table>

  <div class="footer">
    단축키 안내: Ctrl+L 주소창 | Ctrl+F 찾기 | Ctrl+D 북마크 | Ctrl+T 새 탭 | Ctrl+W 탭 닫기 | Ctrl+Tab 전환 | F5 새로고침
  </div>
</body>
</html>"#;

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
  <a class="row-link" href="twfwb://arch">세부 구조 보기</a>
</div>
"#
        ));
    }

    format!(
        r#"<!DOCTYPE html>
<html>
<head>
  <title>tWFWB Benchmark — 마이크로초 파이프라인 스트레스 테스트</title>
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
    <h1>tWFWB Benchmark Suite (48 Structured Rows / 240+ DOM Nodes)</h1>
    <p>하단 상태바의 HTML / CSS / Style / Layout / DisplayList / GPU 마이크로초(us) 계측 수치를 확인하세요.</p>
    <div class="nav">
      <a href="twfwb://welcome">홈으로 (Welcome)</a>
      <a href="twfwb://arch">아키텍처 (Architecture)</a>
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
  <title>tWFWB Architecture — 엔진 &amp; GPU 파이프라인</title>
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
      <img src="twfwb://logo.png" width="44" height="44" alt="tWFWB" />
      <h1>tWFWB 7-Stage Pipeline Architecture</h1>
    </div>
    <p>모든 단계가 단일 바이너리 안에서 Zero-Copy / Arena / GPU Instancing / Async Worker Pool 철학으로 동작합니다.</p>
    <div class="nav">
      <a href="twfwb://welcome">홈으로 (Welcome)</a>
      <a href="twfwb://bench">벤치마크 (Benchmark)</a>
      <a href="twfwb://bookmarks">북마크</a>
    </div>
  </div>

  <table>
    <thead>
      <tr><th>Stage</th><th>Module</th><th>Responsibility</th></tr>
    </thead>
    <tbody>
      <tr><td>Stage 1 · Network Pool</td><td>src/net/</td><td>twfwb://, file://, gzip HTTP/S, NetWorkerPool 병렬 CSS/이미지 로딩</td></tr>
      <tr><td>Stage 2 · HTML5 &amp; Arena DOM</td><td>src/engine/html.rs, arena.rs, dom.rs</td><td>단일 패스 HTML5 토크나이저, 연속 Vec 아레나 DOM, 깊이 제한</td></tr>
      <tr><td>Stage 3 · CSS3 &amp; Cascade</td><td>src/engine/css/, style/</td><td>CSS --var 변수, @media 뷰포트 평가, :hover/:focus, 명시도 캐스케이드</td></tr>
      <tr><td>Stage 4 · Layout Engine</td><td>src/engine/layout/</td><td>Block, Inline(한글 줄바꿈), Flex, Table, Relative/Absolute/Fixed, Form</td></tr>
      <tr><td>Stage 5 · DisplayList &amp; Font</td><td>src/engine/display_list.rs, src/font.rs</td><td>DisplayCommand, PushFixed/PopFixed, fontdue R8 행 단위 더티 아틀라스</td></tr>
      <tr><td>Stage 6 · GPU &amp; Shell</td><td>src/gpu/, src/shell/, src/storage/</td><td>wgpu SDF+이미지 텍스처 배칭, 멀티탭, Ctrl+F, 드래그 복사, 영속 북마크</td></tr>
    </tbody>
  </table>
</body>
</html>"#;
