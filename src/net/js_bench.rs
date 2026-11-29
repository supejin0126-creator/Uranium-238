use std::sync::OnceLock;

static JS_BENCH_HTML: OnceLock<String> = OnceLock::new();

const fn g(r0: u8, r1: u8, r2: u8, r3: u8, r4: u8, r5: u8, r6: u8) -> u64 {
    ((r0 as u64) << 30) | ((r1 as u64) << 25) | ((r2 as u64) << 20) | ((r3 as u64) << 15) | ((r4 as u64) << 10) | ((r5 as u64) << 5) | (r6 as u64)
}

#[rustfmt::skip]
const ASCII_5X7: [u64; 95] = [
    g(0,0,0,0,0,0,0),       g(4,4,4,4,4,0,4),       g(10,10,10,0,0,0,0),    g(10,10,31,10,31,10,10),g(4,15,20,14,5,30,4),
    g(24,25,2,4,8,19,3),    g(12,18,20,8,21,18,13), g(4,4,8,0,0,0,0),       g(2,4,8,8,8,4,2),       g(8,4,2,2,2,4,8),
    g(0,4,21,14,21,4,0),    g(0,4,4,31,4,4,0),      g(0,0,0,0,4,4,8),       g(0,0,0,31,0,0,0),      g(0,0,0,0,0,12,12),
    g(1,2,2,4,8,8,16),      g(14,17,19,21,25,17,14),g(4,12,4,4,4,4,14),     g(14,17,1,6,8,16,31),   g(31,2,4,6,1,17,14),
    g(2,6,10,18,31,2,2),    g(31,16,30,1,1,17,14),  g(6,8,16,30,17,17,14),  g(31,1,2,4,8,8,8),      g(14,17,17,14,17,17,14),
    g(14,17,17,15,1,2,12),  g(0,12,12,0,12,12,0),   g(0,12,12,0,12,4,8),    g(2,4,8,16,8,4,2),      g(0,0,31,0,31,0,0),
    g(8,4,2,1,2,4,8),       g(14,17,1,2,4,0,4),     g(14,17,23,21,23,16,14),g(14,17,17,31,17,17,17),g(30,17,17,30,17,17,30),
    g(14,17,16,16,16,17,14),g(30,17,17,17,17,17,30),g(31,16,16,30,16,16,31),g(31,16,16,30,16,16,16),g(14,17,16,23,17,17,15),
    g(17,17,17,31,17,17,17),g(14,4,4,4,4,4,14),     g(7,2,2,2,2,18,12),     g(17,18,20,24,20,18,17),g(16,16,16,16,16,16,31),
    g(17,27,21,21,17,17,17),g(17,17,25,21,19,17,17),g(14,17,17,17,17,17,14),g(30,17,17,30,16,16,16),g(14,17,17,17,21,18,13),
    g(30,17,17,30,20,18,17),g(15,16,16,14,1,1,30),  g(31,4,4,4,4,4,4),      g(17,17,17,17,17,17,14),g(17,17,17,17,17,10,4),
    g(17,17,17,21,21,27,17),g(17,17,10,4,10,17,17), g(17,17,10,4,4,4,4),    g(31,1,2,4,8,16,31),    g(14,8,8,8,8,8,14),
    g(16,8,8,4,2,2,1),      g(14,2,2,2,2,2,14),     g(4,10,17,0,0,0,0),     g(0,0,0,0,0,0,31),      g(8,4,2,0,0,0,0),
    g(0,0,14,1,15,17,15),   g(16,16,22,25,17,17,30),g(0,0,14,16,16,17,14),  g(1,1,13,19,17,17,15),  g(0,0,14,17,31,16,14),
    g(6,9,8,28,8,8,8),      g(0,15,17,17,15,1,14),  g(16,16,22,25,17,17,17),g(4,0,12,4,4,4,14),     g(2,0,6,2,2,18,12),
    g(16,16,18,20,24,20,18),g(12,4,4,4,4,4,14),     g(0,0,26,21,21,17,17),  g(0,0,22,25,17,17,17),  g(0,0,14,17,17,17,14),
    g(0,0,30,17,30,16,16),  g(0,0,13,19,15,1,1),    g(0,0,22,25,16,16,16),  g(0,0,15,16,14,1,30),   g(8,8,28,8,8,9,6),
    g(0,0,17,17,17,19,13),  g(0,0,17,17,17,10,4),   g(0,0,17,17,21,21,10),  g(0,0,17,10,4,10,17),   g(0,0,17,17,15,1,14),
    g(0,0,31,2,4,8,31),     g(6,8,8,16,8,8,6),      g(4,4,4,4,4,4,4),       g(12,2,2,1,2,2,12),     g(0,0,8,21,2,0,0),
];

fn encode_contours_glyf(contours: &[[(i16, i16); 4]]) -> Vec<u8> {
    if contours.is_empty() {
        return Vec::new();
    }
    let (mut xmin, mut ymin, mut xmax, mut ymax) = (i16::MAX, i16::MAX, i16::MIN, i16::MIN);
    for c in contours {
        for &(x, y) in c {
            xmin = xmin.min(x);
            ymin = ymin.min(y);
            xmax = xmax.max(x);
            ymax = ymax.max(y);
        }
    }
    let n_pts = contours.len() * 4;
    let mut gbuf = Vec::with_capacity(14 + contours.len() * 2 + n_pts * 5);
    for v in [contours.len() as i16, xmin, ymin, xmax, ymax] {
        gbuf.extend_from_slice(&v.to_be_bytes());
    }
    for i in 0..contours.len() {
        gbuf.extend_from_slice(&((i * 4 + 3) as u16).to_be_bytes());
    }
    gbuf.extend_from_slice(&0u16.to_be_bytes());
    gbuf.resize(gbuf.len() + n_pts, 0x01);
    let (mut px, mut py) = (0i16, 0i16);
    for c in contours {
        for &(x, _) in c {
            gbuf.extend_from_slice(&(x - px).to_be_bytes());
            px = x;
        }
    }
    for c in contours {
        for &(_, y) in c {
            gbuf.extend_from_slice(&(y - py).to_be_bytes());
            py = y;
        }
    }
    while gbuf.len() % 4 != 0 {
        gbuf.push(0);
    }
    gbuf
}

fn glyph_contours_5x7(bits: u64) -> Vec<[(i16, i16); 4]> {
    let mut out = Vec::new();
    for row in 0..7 {
        let mask = ((bits >> ((6 - row) * 5)) & 0x1F) as u8;
        let y1 = (7 - row as i16) * 100;
        let mut col = 0;
        while col < 5 {
            if (mask & (1 << (4 - col))) != 0 {
                let c0 = col;
                while col < 5 && (mask & (1 << (4 - col))) != 0 {
                    col += 1;
                }
                let (x0, x1, y0) = (50 + c0 as i16 * 100, 50 + col as i16 * 100, y1 - 100);
                out.push([(x0, y0), (x0, y1), (x1, y1), (x1, y0)]);
            } else {
                col += 1;
            }
        }
    }
    out
}

fn build_bench_mono_ttf() -> Vec<u8> {
    let (mut glyf, mut loca) = (Vec::with_capacity(8192), Vec::with_capacity(97 * 4));
    let (mut max_pts, mut max_contours) = (8u16, 2u16);
    let notdef = [[(50, 0), (50, 700), (550, 700), (550, 0)], [(150, 100), (450, 100), (450, 600), (150, 600)]];
    loca.extend_from_slice(&0u32.to_be_bytes());
    glyf.extend_from_slice(&encode_contours_glyf(&notdef));
    for &bits in &ASCII_5X7 {
        loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
        let contours = glyph_contours_5x7(bits);
        max_pts = max_pts.max((contours.len() * 4) as u16);
        max_contours = max_contours.max(contours.len() as u16);
        glyf.extend_from_slice(&encode_contours_glyf(&contours));
    }
    loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());

    let mut cmap = Vec::with_capacity(44);
    for w in [0u16, 1, 3, 1, 0, 12, 4, 32, 0, 4, 4, 1, 0, 0x007E, 0xFFFF, 0, 0x0020, 0xFFFF, 0xFFE1, 1, 0, 0] {
        cmap.extend_from_slice(&w.to_be_bytes());
    }
    let mut head = Vec::with_capacity(56);
    for d in [0x0001_0000u32, 0x0001_0000, 0, 0x5F0F_3CF5] {
        head.extend_from_slice(&d.to_be_bytes());
    }
    for w in [0x0003u16, 1000] {
        head.extend_from_slice(&w.to_be_bytes());
    }
    head.extend_from_slice(&[0u8; 16]);
    for v in [50i16, 0, 550, 700, 0, 8, 2, 1, 0] {
        head.extend_from_slice(&v.to_be_bytes());
    }
    head.extend_from_slice(&[0, 0]);

    let mut hhea = Vec::with_capacity(36);
    hhea.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    for v in [800i16, -200, 100, 600, 50, 50, 550, 1, 0, 0, 0, 0, 0, 0, 0, 96] {
        hhea.extend_from_slice(&v.to_be_bytes());
    }
    let mut maxp = Vec::with_capacity(32);
    maxp.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    for w in [96u16, max_pts, max_contours] {
        maxp.extend_from_slice(&w.to_be_bytes());
    }
    maxp.resize(32, 0);

    let mut hmtx = Vec::with_capacity(96 * 4);
    for idx in 0..96u16 {
        hmtx.extend_from_slice(&600u16.to_be_bytes());
        hmtx.extend_from_slice(&(if idx == 1 { 0i16 } else { 50i16 }).to_be_bytes());
    }

    let tables: [(&[u8; 4], Vec<u8>); 7] = [(b"cmap", cmap), (b"glyf", glyf), (b"head", head), (b"hhea", hhea), (b"hmtx", hmtx), (b"loca", loca), (b"maxp", maxp)];
    let mut out = Vec::with_capacity(12 + 7 * 16 + 9000);
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    for w in [7u16, 64, 2, 48] {
        out.extend_from_slice(&w.to_be_bytes());
    }
    let mut offset = (12 + 7 * 16) as u32;
    for (tag, data) in &tables {
        out.extend_from_slice(*tag);
        for d in [0u32, offset, data.len() as u32] {
            out.extend_from_slice(&d.to_be_bytes());
        }
        offset += ((data.len() + 3) & !3) as u32;
    }
    for (_, data) in &tables {
        out.extend_from_slice(data);
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    out
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = ((chunk[0] as u32) << 16) | ((*chunk.get(1).unwrap_or(&0) as u32) << 8) | (*chunk.get(2).unwrap_or(&0) as u32);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

pub(super) fn build_js_bench_html() -> String {
    JS_BENCH_HTML
        .get_or_init(|| {
            let ttf_b64 = encode_base64(&build_bench_mono_ttf());
            JS_BENCH_TEMPLATE.replace("__BENCH_MONO_B64__", &ttf_b64)
        })
        .clone()
}

const JS_BENCH_TEMPLATE: &str = r##"<!DOCTYPE html>
<html>
<head>
  <title>Uranium-238 Live JS + DOM Stress Benchmark</title>
  <style>
    @font-face { font-family: 'BenchMono'; src: url("data:font/ttf;base64,__BENCH_MONO_B64__") format("truetype"); }
    :root { --bg: #0b1120; --surface: #111c33; --border: #334155; --accent: #38bdf8; --ok: #10b981; }
    body { background-color: var(--bg); color: #e2e8f0; margin: 0; padding: 10px 16px; font-size: 13px; }
    .mono { font-family: 'BenchMono', monospace; }
    .hero { background: linear-gradient(135deg, #0f172a, #172554); border: 1px solid var(--accent); border-radius: 10px; padding: 10px 14px; margin-bottom: 8px; }
    .hero-top { overflow: hidden; margin-bottom: 6px; }
    .hero-left { float: left; }
    .nav { float: right; }
    .nav a { display: inline-block; background-color: #1e293b; color: var(--accent); border: 1px solid var(--border); padding: 4px 9px; border-radius: 6px; font-weight: bold; font-size: 12px; margin-left: 6px; }
    .clear-line { clear: both; }
    h1 { margin: 0 0 2px 0; font-size: 18px; color: #f8fafc; }
    .sub { margin: 0; color: #94a3b8; font-size: 11px; }
    .orb-wrap { display: inline-block; width: 11px; height: 11px; border-radius: 999px; background-color: var(--ok); margin-right: 7px; animation: pulseOrb 1.2s ease-in-out infinite; }
    .controls { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
    button { background-color: #1e293b; color: #e2e8f0; border: 1px solid var(--border); border-radius: 6px; padding: 5px 11px; font-size: 12px; font-weight: bold; cursor: pointer; }
    .btn-active { background-color: #2563eb; border-color: #60a5fa; color: #ffffff; }
    .btn-run { background-color: #059669; border-color: #34d399; color: #ffffff; }
    .btn-burst { background-color: #7c3aed; border-color: #a78bfa; color: #ffffff; }
    .hud-grid { display: grid; grid-template-columns: repeat(4, 1fr); gap: 8px; margin-bottom: 6px; }
    .hud-box { background-color: var(--surface); border: 1px solid var(--border); border-radius: 8px; padding: 7px 10px; }
    .hud-lbl { color: #94a3b8; font-size: 11px; margin-bottom: 2px; }
    .hud-val { color: #38bdf8; font-size: 14px; font-weight: bold; }
    .hud-sub { color: #cbd5e1; font-size: 11px; margin-top: 2px; }
    .hud-ok { color: #34d399; }
    .stage-bar { background-color: var(--surface); border: 1px solid var(--border); border-radius: 8px; padding: 6px 10px; margin-bottom: 8px; display: flex; flex-wrap: wrap; gap: 14px; align-items: center; }
    .stage-item { font-size: 12px; color: #cbd5e1; }
    .stage-val { color: #fbbf24; font-weight: bold; }
    .sweep-track { width: 120px; height: 8px; background-color: #0f172a; border: 1px solid #334155; border-radius: 999px; overflow: hidden; margin-top: 4px; }
    .sweep-pill { width: 32px; height: 8px; background-color: #38bdf8; border-radius: 999px; animation: sweepSlide 1.3s ease-in-out infinite alternate; }
    .float-grid { overflow: hidden; margin-bottom: 6px; }
    .bench-card { float: left; width: 24%; margin: 0 1% 6px 0; box-sizing: border-box; background-color: var(--surface); border: 1px solid var(--border); border-radius: 7px; padding: 6px 8px; transition: transform 0.18s ease-out, background-color 0.18s ease, border-color 0.18s ease; }
    .bench-card:hover { transform: translateY(-2px); border-color: #38bdf8; }
    .bench-card.hot { background-color: #172554; border-color: #f59e0b; }
    .card-id { color: #f8fafc; font-size: 11px; font-weight: bold; }
    .card-badge { float: right; background-color: #1e3a8a; color: #93c5fd; border-radius: 999px; padding: 1px 6px; font-size: 10px; font-weight: bold; }
    .card-badge.hot { background-color: #78350f; color: #fde68a; }
    .bar-track { width: 100%; height: 6px; background-color: #0f172a; border: 1px solid #1e293b; border-radius: 4px; margin: 4px 0; overflow: hidden; }
    .bar-fill { height: 6px; width: 30%; background-color: #38bdf8; transition: background-color 0.2s ease; }
    .card-meta { color: #94a3b8; font-size: 10px; }
    .footer-note { background-color: #0f172a; border: 1px solid #1e293b; border-radius: 7px; padding: 7px 12px; color: #94a3b8; font-size: 11px; }
    @keyframes pulseOrb { 0% { transform: scale(1); opacity: 0.72; } 50% { transform: scale(1.22); opacity: 1; } 100% { transform: scale(1); opacity: 0.72; } }
    @keyframes sweepSlide { from { transform: translateX(0px); } to { transform: translateX(88px); } }
  </style>
</head>
<body>
  <div class="hero">
    <div class="hero-top">
      <div class="hero-left">
        <h1><span id="live-orb" class="orb-wrap"></span>Uranium-238 Live JS + DOM Stress Benchmark</h1>
        <p class="sub">ES6+ Class/Map/Set · Multi-Stage async/await · Float Cards · @keyframes + transition · BenchMono @font-face</p>
      </div>
      <div class="nav">
        <a href="uranium://welcome">Home</a>
        <a href="uranium://js-lab">JS Lab</a>
        <a href="uranium://async-lab">Async Lab</a>
        <a href="uranium://motion-lab">Motion Lab</a>
      </div>
      <div class="clear-line"></div>
    </div>
    <div class="controls">
      <button id="btn-light" type="button" class="btn-active">Light (1x)</button>
      <button id="btn-heavy" type="button">Heavy (2x)</button>
      <button id="btn-extreme" type="button">Extreme (3x)</button>
      <button id="btn-toggle" type="button" class="btn-run">Start / Pause</button>
      <button id="btn-burst" type="button" class="btn-burst">Run Burst</button>
      <button id="btn-reset" type="button">Reset</button>
    </div>
  </div>
  <div class="hud-grid">
    <div class="hud-box">
      <div class="hud-lbl">Live FPS / Frame Time (ms)</div>
      <div id="hud-fps" class="hud-val mono">60.0 FPS</div>
      <div id="hud-frame" class="hud-sub mono">Frame: 16.00 ms</div>
    </div>
    <div class="hud-box">
      <div class="hud-lbl">Active Nodes / Ticks Completed</div>
      <div id="hud-nodes" class="hud-val mono">0 nodes</div>
      <div class="hud-sub mono">Ticks Completed: <span id="hud-ticks">0</span></div>
    </div>
    <div class="hud-box">
      <div class="hud-lbl">Intensity / Registry</div>
      <div id="hud-mode" class="hud-val mono">Light (1x) | RUNNING</div>
      <div id="hud-reg" class="hud-sub mono">Map:0 Set:0</div>
    </div>
    <div class="hud-box">
      <div class="hud-lbl">Errors / Compositor Sweep</div>
      <div class="hud-val hud-ok mono"><span id="hud-errors">0</span> Errors</div>
      <div class="sweep-track"><div id="sweep-pill" class="sweep-pill"></div></div>
    </div>
  </div>
  <div class="stage-bar mono">
    <span class="stage-item">ES6+ Data: <span id="st-es6" class="stage-val">0.00 ms</span></span>
    <span class="stage-item">Async Stages: <span id="st-async" class="stage-val">0.00 ms</span></span>
    <span class="stage-item">querySelectorAll: <span id="st-qsa" class="stage-val">0.00 ms</span></span>
    <span class="stage-item">DOM Mutate: <span id="st-dom" class="stage-val">0.00 ms</span></span>
    <span class="stage-item">Total Tick: <span id="st-total" class="stage-val">0.00 ms</span></span>
  </div>
  <div id="bench-grid" class="float-grid"></div>
  <div class="clear-line"></div>
  <div id="footer-status" class="footer-note mono">Ready: BenchMono + CSS float grid + ES6+ async pipeline active</div>
  <script>
    class BaseRunner {
      constructor(name, weight = 1) { this.name = name; this.weight = weight; this.runs = 0; }
      stepBase(tick) { this.runs += 1; return (tick * 19 + this.weight * 31) % 100; }
    }
    class BenchTask extends BaseRunner {
      constructor(id, lane, tags = []) {
        super("Task", (id % 5) + 1);
        this.id = id; this.lane = lane; this.tags = tags; this.score = (id * 13) % 97; this.hot = false;
      }
      advance(tick, factor) {
        const baseVal = super.stepBase(tick);
        const score = (baseVal + this.score * 3 + factor * 11) % 100;
        this.score = score; this.hot = score >= 62;
        return { id: this.id, score, hot: this.hot, lane: this.lane };
      }
    }
    const PROFILES = {
      light: { mode: "light", label: "Light (1x)", factor: 1, cardCount: 8, qsaSweeps: 2 },
      heavy: { mode: "heavy", label: "Heavy (2x)", factor: 2, cardCount: 16, qsaSweeps: 4 },
      extreme: { mode: "extreme", label: "Extreme (3x)", factor: 3, cardCount: 24, qsaSweeps: 6 }
    };
    const taskRegistry = new Map();
    const activeTags = new Set();
    let state = { ...PROFILES.light, running: true, ticks: 0, errors: 0 };
    let lastFrameAt = 0, emaFrameMs = 16.0, rafId = 0, tickBusy = false;
    const gridEl = document.getElementById("bench-grid");
    const modeButtons = { light: document.getElementById("btn-light"), heavy: document.getElementById("btn-heavy"), extreme: document.getElementById("btn-extreme") };

    function ensureCardCount(targetCount) {
      const existing = [...gridEl.querySelectorAll(".bench-card")];
      while (existing.length < targetCount) {
        const idx = existing.length, lane = "L" + (idx % 4);
        taskRegistry.set(idx, new BenchTask(idx, lane, [lane, "float"]));
        const card = document.createElement("div");
        card.className = "bench-card"; card.dataset.id = String(idx);
        card.innerHTML = `<span class="card-id mono">TASK #${idx + 1}</span><span class="card-badge mono">${lane}</span><div class="clear-line"></div><div class="bar-track"><div class="bar-fill"></div></div><div class="card-meta mono">init</div>`;
        gridEl.appendChild(card); existing.push(card);
      }
      while (existing.length > targetCount) {
        const drop = existing.pop();
        taskRegistry.delete(Number(drop.dataset.id));
        drop.remove();
      }
    }
    function updateModeHud() {
      for (const [k, btn] of Object.entries(modeButtons)) btn.className = k === state.mode ? "btn-active" : "";
      document.getElementById("hud-mode").textContent = `${state.label} | ${state.running ? "RUNNING" : "PAUSED"}`;
      const animState = state.running ? "running" : "paused";
      document.getElementById("live-orb").style.animationPlayState = animState;
      document.getElementById("sweep-pill").style.animationPlayState = animState;
    }
    async function runBenchTick() {
      if (tickBusy) return;
      tickBusy = true;
      try {
        const t0 = performance.now();
        const snap = { ...state };
        const { factor, cardCount, qsaSweeps, ticks } = snap;
        const nextTick = ticks + 1;
        ensureCardCount(cardCount);
        activeTags.clear();
        const collected = await Promise.resolve([...taskRegistry.entries()]);
        const t1 = performance.now();
        const computed = [];
        for (const [id, task] of collected) {
          const item = task.advance(nextTick, factor);
          activeTags.add(item.hot ? "hot-" + item.lane : item.lane);
          computed.push(item);
        }
        const stageResults = await Promise.resolve([...computed]);
        const t2 = performance.now();
        let cards = [], badges = [], bars = [], metas = [];
        for (let s = 0; s < qsaSweeps; s++) {
          cards = [...document.querySelectorAll(".bench-card")];
          badges = document.querySelectorAll(".card-badge");
          bars = document.querySelectorAll(".bar-fill");
          metas = document.querySelectorAll(".card-meta");
        }
        const [firstCard, ...tailCards] = cards;
        const t3 = performance.now();
        for (let i = 0; i < stageResults.length && i < cards.length; i++) {
          const { score, hot, lane } = stageResults[i];
          cards[i].className = hot ? "bench-card hot" : "bench-card";
          cards[i].dataset.hot = hot ? "1" : "0";
          badges[i].className = hot ? "card-badge hot mono" : "card-badge mono";
          badges[i].textContent = hot ? `HOT ${score}%` : `${lane} ${score}%`;
          bars[i].style.width = Math.max(10, score) + "%";
          bars[i].style.backgroundColor = hot ? "#f59e0b" : "#38bdf8";
          if (i % 8 === 0) metas[i].innerHTML = `<span class="mono">T${nextTick}</span> · #${i + 1} (${score}%)`;
          else metas[i].textContent = `T${nextTick} · #${i + 1} (${score}%)`;
        }
        if (firstCard) firstCard.dataset.lead = String(tailCards.length);
        const t4 = performance.now();
        const dt = lastFrameAt > 0 ? t4 - lastFrameAt : 16.0;
        lastFrameAt = t4;
        emaFrameMs = emaFrameMs * 0.7 + (dt > 0.05 ? dt : 16.0) * 0.3;
        const fps = Math.min(240.0, 1000.0 / Math.max(1.0, emaFrameMs));
        const activeNodes = document.querySelectorAll("*").length;
        state = { ...state, ticks: nextTick };
        document.getElementById("hud-fps").textContent = fps.toFixed(1) + " FPS";
        document.getElementById("hud-frame").textContent = "Frame: " + emaFrameMs.toFixed(2) + " ms";
        document.getElementById("hud-nodes").textContent = activeNodes + " nodes";
        document.getElementById("hud-ticks").textContent = String(nextTick);
        document.getElementById("hud-reg").textContent = `Map:${taskRegistry.size} Set:${activeTags.size}`;
        document.getElementById("hud-errors").textContent = String(state.errors);
        document.getElementById("st-es6").textContent = (t1 - t0).toFixed(2) + " ms";
        document.getElementById("st-async").textContent = (t2 - t1).toFixed(2) + " ms";
        document.getElementById("st-qsa").textContent = (t3 - t2).toFixed(2) + " ms";
        document.getElementById("st-dom").textContent = (t4 - t3).toFixed(2) + " ms";
        document.getElementById("st-total").textContent = (t4 - t0).toFixed(2) + " ms";
        document.getElementById("footer-status").textContent = `Tick #${nextTick} (${state.label}) · ${cards.length} floated cards · ${activeNodes} DOM nodes · Errors: ${state.errors}`;
      } catch (err) {
        state = { ...state, errors: state.errors + 1 };
        document.getElementById("hud-errors").textContent = String(state.errors);
        console.error("js-bench tick error:", err);
      } finally { tickBusy = false; }
    }
    function scheduleLoop() {
      if (!state.running) return;
      rafId = requestAnimationFrame(() => { if (!state.running) return; runBenchTick(); scheduleLoop(); });
    }
    function setIntensity(key) { state = { ...state, ...PROFILES[key] }; updateModeHud(); runBenchTick(); }
    document.getElementById("btn-light").addEventListener("click", () => setIntensity("light"));
    document.getElementById("btn-heavy").addEventListener("click", () => setIntensity("heavy"));
    document.getElementById("btn-extreme").addEventListener("click", () => setIntensity("extreme"));
    document.getElementById("btn-toggle").addEventListener("click", () => {
      state = { ...state, running: !state.running };
      if (!state.running && rafId) { cancelAnimationFrame(rafId); rafId = 0; }
      updateModeHud();
      if (state.running) scheduleLoop();
    });
    document.getElementById("btn-burst").addEventListener("click", async () => { await runBenchTick(); await runBenchTick(); await runBenchTick(); });
    document.getElementById("btn-reset").addEventListener("click", () => {
      state = { ...PROFILES.light, running: state.running, ticks: 0, errors: 0 };
      lastFrameAt = 0; emaFrameMs = 16.0; taskRegistry.clear(); activeTags.clear();
      gridEl.innerHTML = ""; ensureCardCount(state.cardCount); updateModeHud();
      const activeNodes = document.querySelectorAll("*").length;
      document.getElementById("hud-nodes").textContent = activeNodes + " nodes";
      document.getElementById("hud-ticks").textContent = "0";
      document.getElementById("hud-reg").textContent = `Map:${taskRegistry.size} Set:0`;
      document.getElementById("hud-errors").textContent = "0";
      document.getElementById("footer-status").textContent = `Reset to ${state.label} · ${state.cardCount} floated cards · ${activeNodes} DOM nodes`;
    });
    updateModeHud(); runBenchTick(); scheduleLoop();
  </script>
</body>
</html>"##;
