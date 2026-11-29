use super::url::{escape_html, percent_decode_form, percent_encode};

pub(super) fn build_search_html(query: &str) -> String {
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
    let clean_term = term.trim();
    let safe_term = escape_html(clean_term);
    let web_search_banner = if clean_term.is_empty() {
        String::new()
    } else {
        let encoded_q = percent_encode(clean_term);
        format!(
            "<div class=\"ext-search\"><a href=\"https://html.duckduckgo.com/html/?q={encoded_q}\">외부 웹에서 &quot;{safe_term}&quot; 검색하기 (DuckDuckGo HTML) -&gt;</a> · <a href=\"https://example.com\">example.com</a></div>"
        )
    };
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
            "uranium://welcome",
            "Uranium-238 홈 (Welcome)",
            "Arena DOM, Flexbox, GPU SDF, Form, Table, Image",
        ),
        (
            "uranium://lab",
            "Uranium-238 Modern CSS Lab",
            "CSS Grid, calc(), linear-gradient, box-shadow, inline SVG, inner scroll, checkbox/radio/select",
        ),
        (
            "uranium://js-lab",
            "Uranium-238 JavaScript Engine Lab",
            "Custom Rust JS VM, DOM/Event bindings, reactive counter, Todo app, localStorage & Console REPL",
        ),
        (
            "uranium://async-lab",
            "Uranium-238 Async JS Lab",
            "Promise, async/await, fetch(), setTimeout/setInterval, requestAnimationFrame & <script src>",
        ),
        (
            "uranium://motion-lab",
            "Uranium-238 Motion Lab",
            "CSS transform, transition, @keyframes, position: sticky & 60fps GPU compositor",
        ),
        (
            "uranium://js-bench",
            "Uranium-238 Live JS+DOM Stress Benchmark",
            "ES6+ class/Map/Set, multi-stage async/await, floated cards, @keyframes/@font-face & live FPS HUD",
        ),
        (
            "uranium://bench",
            "Uranium-238 Benchmark Suite",
            "48 rows stress test, microsecond layout & flex timing",
        ),
        (
            "uranium://bench-100k",
            "Uranium-238 100k DOM Stress Benchmark",
            "~100,000 mixed HTML/CSS nodes (Grid, Table, SVG, Scroll, Forms)",
        ),
        (
            "uranium://bench-1m",
            "Uranium-238 1M DOM Stress Benchmark",
            "~1,000,000 mixed HTML/CSS nodes (Parallel Engine + Viewport Culling)",
        ),
        (
            "uranium://arch",
            "Uranium-238 Architecture",
            "7-stage pipeline, CSS custom properties, fixed positioning, fontdue",
        ),
        (
            "uranium://bookmarks",
            "Saved Bookmarks (북마크)",
            "Persistent Ctrl+D bookmarks table",
        ),
        (
            "uranium://history",
            "Browsing History (방문 기록)",
            "Persistent visited URLs history table",
        ),
        (
            "uranium://downloads",
            "Downloads Manager (다운로드)",
            "Saved downloaded files & status (Ctrl+J)",
        ),
        (
            "uranium://storage",
            "Web Storage (localStorage)",
            "Origin-scoped persisted localStorage keys",
        ),
    ];
    let lower_term = clean_term.to_ascii_lowercase();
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
            "<tr><td colspan=\"2\">'{safe_term}'에 대한 내장 검색 결과가 없습니다. <a href=\"uranium://welcome\">홈으로 돌아가기</a></td></tr>"
        ));
    }

    format!(
        r#"<!DOCTYPE html>
<html>
<head>
  <title>Uranium-238 Search — {safe_term}</title>
  <style>
    :root {{ --bg: #0b1120; --card: #111c33; --border: #334155; --accent: #38bdf8; }}
    body {{ background-color: var(--bg); color: #e2e8f0; margin: 0; padding: 28px; font-size: 14px; }}
    .card {{ background-color: var(--card); border: 1px solid var(--accent); border-radius: 12px; padding: 20px; margin-bottom: 18px; }}
    h1 {{ color: var(--accent); font-size: 22px; margin: 0 0 10px 0; }}
    form {{ display: flex; gap: 10px; flex-wrap: wrap; }}
    input {{ background-color: #0f172a; color: #f8fafc; border: 1px solid var(--border); border-radius: 6px; padding: 8px 12px; width: 320px; }}
    button {{ background-color: #2563eb; color: #ffffff; border: 0; border-radius: 6px; padding: 8px 16px; font-weight: bold; }}
    .ext-search {{ margin-top: 12px; background-color: #0c4a6e; border: 1px solid var(--accent); border-radius: 8px; padding: 10px 14px; }}
    .ext-search a {{ color: #e0f2fe; font-weight: bold; }}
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
    <form action="uranium://search" method="GET">
      <input type="text" name="q" value="{safe_term}" placeholder="검색어 입력..." />
      <button type="submit">다시 검색 (Search)</button>
      <a href="uranium://welcome">홈으로</a>
    </form>
    {web_search_banner}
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

pub(super) const BUILTIN_WELCOME_HTML: &str = r#"<!DOCTYPE html>
<html>
<head>
  <title>Uranium-238 — 세계에서 가장 빠른 웹 브라우저</title>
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
      margin-bottom: 12px;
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
    .web-btn {
      background-color: #0284c7;
      color: #ffffff;
      border: 0;
      border-radius: 7px;
      padding: 9px 16px;
      font-size: 14px;
      font-weight: bold;
    }
    .web-btn:hover {
      background-color: #38bdf8;
      color: #0f172a;
    }
    .section-label {
      color: var(--text-muted);
      font-size: 12px;
      font-weight: bold;
      margin: 10px 0 8px 0;
    }
    .nav {
      display: flex;
      flex-wrap: wrap;
      gap: 10px;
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
    .btn-web {
      background-color: #0f172a;
      color: #cbd5e1;
      border: 1px solid var(--border);
      padding: 7px 13px;
      border-radius: 7px;
      font-size: 13px;
      font-weight: bold;
    }
    .btn-web:hover {
      border: 1px solid var(--accent);
      color: #f8fafc;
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
      <img src="uranium://logo.png" width="52" height="52" alt="Uranium-238 Logo" />
      <div>
        <div class="badge-row">
          <span class="badge">RUST + WGPU</span>
          <span class="badge-green">CSS VARS + TABLE + IMG</span>
          <span class="badge">NON-BLOCKING NET</span>
          <span class="badge">Uranium-238 CORE</span>
        </div>
        <h1>Uranium-238 — 초고속 순수 Rust 웹 브라우저 엔진</h1>
      </div>
    </div>
    <p class="subtitle">
      외부 렌더링 엔진(Chromium/WebKit) 없이 Rust로 직접 설계한 아레나 DOM, CSS · Async JS · GPU 컴포지터로
      내장 데모는 물론 실제 외부 웹사이트까지 빠르게 탐색하세요.
    </p>
    <form class="search-form" action="uranium://search" method="GET">
      <input class="search-input" type="text" name="q" placeholder="내장 페이지 검색 (예: bench, arch, bookmarks)..." />
      <button class="search-btn" type="submit">검색 (Search)</button>
    </form>
    <form class="search-form" action="https://html.duckduckgo.com/html/" method="GET">
      <input class="search-input" type="text" name="q" placeholder="외부 웹 검색 (DuckDuckGo HTML) 또는 주소창에 키워드/URL 입력..." />
      <button class="web-btn" type="submit">웹 검색 (Web Search)</button>
    </form>
    <div class="nav">
      <a class="btn" href="uranium://bench">성능 벤치마크 페이지 (Benchmark)</a>
      <a class="btn-secondary" href="uranium://bench-100k">100k DOM 스트레스 (100k Nodes)</a>
      <a class="btn-secondary" href="uranium://lab">Modern CSS 랩 (Grid/SVG/Forms)</a>
      <a class="btn-secondary" href="uranium://js-lab">JS 엔진 랩 (JS Lab)</a>
      <a class="btn-secondary" href="uranium://async-lab">비동기 JS 랩 (Async Lab)</a>
      <a class="btn-secondary" href="uranium://motion-lab">모션 랩 (Motion Lab)</a>
      <a class="btn-secondary" href="uranium://js-bench">JS+DOM 벤치마크 (JS Bench)</a>
      <a class="btn-secondary" href="uranium://arch">엔진 아키텍처 (Architecture)</a>
      <a class="btn-secondary" href="uranium://bookmarks">★ 북마크 (Bookmarks)</a>
      <a class="btn-secondary" href="uranium://history">방문 기록 (History)</a>
    </div>
    <div class="section-label">주요 외부 웹사이트 바로가기 (External Web)</div>
    <div class="nav">
      <a class="btn-web" href="https://www.google.com">Google</a>
      <a class="btn-web" href="https://html.duckduckgo.com/html/">DuckDuckGo HTML</a>
      <a class="btn-web" href="https://ko.wikipedia.org">Wikipedia (KO)</a>
      <a class="btn-web" href="https://en.wikipedia.org">Wikipedia (EN)</a>
      <a class="btn-web" href="https://namu.wiki">나무위키</a>
      <a class="btn-web" href="https://github.com">GitHub</a>
      <a class="btn-web" href="https://news.ycombinator.com">Hacker News</a>
      <a class="btn-web" href="https://docs.rs">Docs.rs</a>
      <a class="btn-web" href="https://www.rust-lang.org">Rust-lang</a>
      <a class="btn-web" href="https://example.com">example.com</a>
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
        UTF-8/한글 줄바꿈, CSS --var, @media, position: relative/absolute/fixed/sticky, table 다단 배치를 지원합니다.
      </p>
    </div>
    <div class="card">
      <div class="card-title">3. GPU 인스턴스 &amp; 실웹 네트워크</div>
      <p class="card-body">
        SDF 라운드 사각형, R8 글리프 아틀라스, CPU SVG 래스터라이저, data: URI, HTTP(S) 쿠키/프록시/비동기 풀로 동작합니다.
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
      <tr><td>북마크 &amp; 방문 기록 저장</td><td>Ctrl+D / ★ / uranium://bookmarks / uranium://history</td><td>Persistent</td></tr>
    </tbody>
  </table>

  <div class="footer">
    단축키 안내: Ctrl+L 주소창 | Ctrl+F / F3 찾기 | Ctrl+D 북마크 | Ctrl+H 기록 | Ctrl+Shift+O 북마크창 | Ctrl+T 새 탭 | Ctrl+Shift+T 닫은 탭 복구 | Ctrl+Shift+D 탭 복제 | Ctrl+1~9 탭 이동 | Ctrl+W 닫기 | Alt+R 읽기 모드 | Alt+Home 홈 | Ctrl+휠 줌 | F5 새로고침
  </div>
</body>
</html>"#;
