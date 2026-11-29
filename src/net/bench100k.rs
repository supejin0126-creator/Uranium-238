use std::fmt::Write as _;

const BENCH_SECTION_COUNT: usize = 521;

const BENCH_100K_HEAD: &str = r##"<!DOCTYPE html><html><head><title>Uranium-238 100k DOM Stress Benchmark</title><style>:root { --bg: #0b1120; --surface: #111c33; --border: #283548; --accent: #38bdf8; --ok: #10b981; }body { background-color: var(--bg); color: #e2e8f0; margin: 0; padding: 20px; font-size: 13px; }.hero { background: linear-gradient(135deg, #0f172a, #1e293b); border: 1px solid var(--border); border-radius: 10px; padding: 16px; margin-bottom: 14px; box-shadow: 0 4px 12px rgba(0,0,0,0.35); }.top-bar { display: flex; justify-content: space-between; align-items: center; gap: 10px; }.topnav { display: flex; gap: 8px; flex-wrap: wrap; }.topnav a { color: #ffffff; background-color: #1d4ed8; padding: 6px 10px; border-radius: 6px; font-weight: bold; font-size: 12px; }h1 { margin: 0 0 6px 0; font-size: 20px; color: var(--accent); }.mod { background-color: var(--surface); border: 1px solid var(--border); border-radius: 8px; padding: 10px; margin-bottom: 10px; }.mod-hd { display: flex; justify-content: space-between; align-items: center; gap: 8px; margin-bottom: 8px; }.mod-hd h2 { margin: 0; font-size: 14px; color: #f8fafc; }.badge { background-color: #1e3a8a; color: #93c5fd; padding: 2px 7px; border-radius: 999px; font-size: 11px; font-weight: bold; }.more { color: #38bdf8; font-size: 12px; font-weight: bold; }.grid { display: grid; grid-template-columns: repeat(4, 1fr); gap: 8px; width: calc(100% - 2px); margin-bottom: 8px; }.card { background-color: #0f172a; border: 1px solid #1e293b; border-radius: 6px; padding: 8px; }.card:nth-child(even) { border-color: #334155; background-color: #132038; }.card-top { display: flex; justify-content: space-between; font-size: 12px; margin-bottom: 4px; }.card-top code { color: #93c5fd; }.desc { margin: 0 0 4px 0; font-size: 11px; color: #cbd5e1; }.tags { display: flex; gap: 6px; margin: 0 0 4px 0; padding: 0 0 0 14px; font-size: 11px; color: var(--ok); }.actions { display: flex; justify-content: space-between; align-items: center; }.actions a { color: #60a5fa; font-size: 11px; }table { width: 100%; border: 1px solid #1e293b; border-radius: 6px; margin-bottom: 8px; }th { background-color: #1e293b; color: #f8fafc; padding: 4px 8px; font-size: 11px; }td { padding: 4px 8px; border-top: 1px solid #1e293b; font-size: 11px; color: #cbd5e1; }tbody tr:nth-child(odd) { background-color: #0e172a; }.scroll-panel { overflow: auto; max-height: 76px; border: 1px solid #1e293b; border-radius: 6px; padding: 6px 10px; margin-bottom: 8px; background-color: #0b1324; }.scroll-panel ol { margin: 0; padding: 0 0 0 18px; }.scroll-panel li { font-size: 11px; margin-bottom: 2px; }.mini-form { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; font-size: 11px; }.mini-form input, .mini-form select, .mini-form button { font-size: 11px; }.footer { background-color: #0f172a; border: 1px solid var(--border); border-radius: 8px; padding: 12px; color: #94a3b8; font-size: 12px; }</style></head><body><header class="hero"><div class="top-bar"><img src="uranium://logo.png" width="40" height="40" alt="Uranium-238"/><div><h1>Uranium-238 100k DOM Stress Benchmark</h1><p>Real-world mixed HTML &amp; CSS (~100,000 DOM nodes): Flex, 4-col Grid, Table, SVG, Scroll, Forms, 한글/UTF-8</p></div><nav class="topnav"><a href="uranium://welcome">Home</a><a href="uranium://bench">Bench 48</a><a href="uranium://lab">CSS Lab</a><a href="uranium://arch">Architecture</a></nav></div><form class="mini-form" action="uranium://search" method="GET"><input type="text" name="q" placeholder="Filter 100k modules..."/><select><option>All Stages</option><option>HTML + CSS</option><option>Layout + Display</option></select><button type="submit">Run Search</button></form></header><main>"##;

/// Generates a realistic ~100,000-node HTML document exercising Grid, Flex, Table, SVG, Forms, and Korean/English inline text.
pub(super) fn build_bench_100k_html() -> String {
    let mut html = String::with_capacity(960 * 1024);
    html.push_str(BENCH_100K_HEAD);

    for i in 1..=BENCH_SECTION_COUNT {
        let _ = write!(
            html,
            r##"<section class="mod"><div class="mod-hd"><h2>Section {i:03} · 성능 블록</h2><span class="badge">NODE #{i:03}</span><a class="more" href="uranium://arch">구조</a></div><div class="grid">"##
        );
        for c in 1..=4 {
            let _ = write!(
                html,
                r##"<article class="card"><div class="card-top"><strong>Card {c}</strong><code>#{i}-{c}</code></div><p class="desc">빠른 <em>UTF-8</em> 및 <span>한글</span></p><ul class="tags"><li>Fast</li><li>Zero-Copy</li></ul><div class="actions"><a href="uranium://welcome">열기</a><svg width="24" height="24" viewBox="0 0 24 24"><rect x="2" y="2" width="8" height="8" fill="#38bdf8"/><circle cx="16" cy="8" r="4" fill="#10b981"/><line x1="2" y1="18" x2="22" y2="18" stroke="#f59e0b" stroke-width="2"/></svg></div></article>"##
            );
        }
        let _ = write!(
            html,
            r##"</div><table><thead><tr><th>모듈</th><th>지표</th><th>Latency</th><th>상태</th></tr></thead><tbody><tr><td>DOM</td><td>Arena</td><td>0.8ms</td><td>OK</td></tr><tr><td>CSS</td><td>Var/Calc</td><td>0.5ms</td><td>OK</td></tr><tr><td>Grid</td><td>4-Col</td><td>1.1ms</td><td>OK</td></tr><tr><td colspan="2">Summary #{i:03}</td><td>2.4ms</td><td>PASS</td></tr></tbody></table><div class="scroll-panel"><ol><li>항목 <span>A-{i}</span></li><li>항목 <span>B-{i}</span></li><li>항목 <span>C-{i}</span></li><li>항목 <span>D-{i}</span></li><li>항목 <span>E-{i}</span></li></ol></div><form class="mini-form" action="uranium://search" method="GET"><input type="text" name="q" value="q{i}"/><label><input type="checkbox" checked/>활성</label><label><input type="radio" name="r{i}" checked/>옵션</label><select><option>빠름</option><option>정밀</option></select><button type="submit">전송</button></form></section>"##
        );
    }

    html.push_str(r##"</main><footer class="footer">Uranium-238 100k DOM Benchmark Completed · Arena DOM + Indexed Layout + Viewport Culling</footer></body></html>"##);
    html
}
