pub(super) const BUILTIN_LAB_HTML: &str = r##"<!DOCTYPE html>
<html>
<head>
  <title>Uranium-238 Phase 3 Lab — Modern CSS, Grid, SVG &amp; Interactive Forms</title>
  <style>
    :root {
      --bg: #0b1120;
      --surface: #111c33;
      --border: #334155;
      --accent: #38bdf8;
      --text: #e2e8f0;
    }
    body {
      background-color: var(--bg);
      color: var(--text);
      margin: 0;
      padding: 24px;
      font-size: 14px;
    }
    .hero {
      background-image: linear-gradient(135deg, #1d4ed8, #0891b2);
      box-shadow: 0 10px 24px 0 rgba(0, 0, 0, 0.45);
      border-radius: 14px;
      padding: calc(12px + 10px);
      margin-bottom: 20px;
      width: calc(100% - 44px);
    }
    .hero h1 {
      color: #ffffff;
      font-size: 24px;
      margin: 0 0 8px 0;
    }
    .hero p {
      color: #e0f2fe;
      margin: 0 0 14px 0;
    }
    .nav {
      display: flex;
      gap: 10px;
    }
    .nav a {
      background-color: rgba(15, 23, 42, 0.72);
      color: #f8fafc;
      padding: 7px 14px;
      border-radius: 7px;
      font-weight: bold;
      font-size: 13px;
    }
    .grid-demo {
      display: grid;
      grid-template-columns: repeat(3, 1fr);
      gap: 16px;
      margin-bottom: 20px;
    }
    .card {
      background-color: var(--surface);
      border: 1px solid var(--border);
      border-radius: 10px;
      padding: 16px;
      box-shadow: 0 6px 16px 0 rgba(0, 0, 0, 0.35);
    }
    .card-wide {
      grid-column: span 2;
      background-image: linear-gradient(90deg, #1e293b, #0f2942);
      border: 1px solid #38bdf8;
      border-radius: 10px;
      padding: 16px;
      box-shadow: 0 6px 16px 0 rgba(14, 165, 233, 0.22);
    }
    h2 {
      color: var(--accent);
      font-size: 16px;
      margin: 0 0 10px 0;
    }
    .calc-bar {
      width: calc(100% - 24px);
      background-image: linear-gradient(90deg, #2563eb, #7c3aed);
      color: #ffffff;
      border-radius: 6px;
      padding: calc(4px + 4px) 12px;
      font-weight: bold;
      font-size: 13px;
      margin-top: 8px;
    }
    .scroll-box {
      height: 120px;
      overflow: auto;
      background-color: #0f172a;
      border: 1px solid var(--border);
      border-radius: 8px;
      padding: 10px;
    }
    .scroll-item {
      padding: 6px 8px;
      border-bottom: 1px solid #1e293b;
      color: #cbd5e1;
    }
    .form-grid {
      display: flex;
      gap: 14px;
      align-items: center;
      margin-bottom: 12px;
    }
    .text-in {
      background-color: #0f172a;
      color: #f8fafc;
      border: 1px solid var(--border);
      border-radius: 6px;
      padding: 7px 10px;
      width: 200px;
    }
    .submit-btn {
      background-image: linear-gradient(180deg, #10b981, #059669);
      color: #ffffff;
      border: 0;
      border-radius: 7px;
      padding: 8px 16px;
      font-weight: bold;
    }
    input:checked {
      border: 2px solid #38bdf8;
    }
    .hint {
      color: #94a3b8;
      font-size: 12px;
      margin-top: 8px;
    }
  </style>
</head>
<body>
  <div class="hero" id="lab-hero">
    <h1>Uranium-238 Modern CSS Lab — Grid, calc(), SDF Shaders &amp; SVG</h1>
    <p>CSS Grid (repeat/fr/span), calc(), GPU linear-gradient + box-shadow, Inline Vector SVG, Inner Overflow Scrolling, Interactive Checkbox / Radio / Select Form Controls.</p>
    <div class="nav">
      <a href="uranium://welcome">홈 (Welcome)</a>
      <a href="uranium://bench">벤치마크 (Bench)</a>
      <a href="uranium://arch">아키텍처 (Arch)</a>
    </div>
  </div>

  <div class="grid-demo" id="grid-container">
    <div class="card">
      <h2>1. CSS Grid &amp; calc()</h2>
      <p>3-column <code>repeat(3, 1fr)</code> track layout with dynamic <code>calc()</code> sizing below:</p>
      <div class="calc-bar">width: calc(100% - 24px)</div>
    </div>

    <div class="card">
      <h2>2. Inline Vector &lt;svg&gt;</h2>
      <svg width="260" height="100" viewBox="0 0 260 100">
        <rect x="6" y="8" width="64" height="44" rx="8" fill="#2563eb" stroke="#93c5fd" stroke-width="2" />
        <circle cx="110" cy="30" r="20" fill="#10b981" stroke="#a7f3d0" stroke-width="2" />
        <ellipse cx="168" cy="30" rx="24" ry="15" fill="#7c3aed" stroke="#ddd6fe" stroke-width="2" />
        <line x1="12" y1="74" x2="248" y2="74" stroke="#38bdf8" stroke-width="3" />
        <polygon points="216,12 246,48 196,48" fill="#f59e0b" stroke="#fef3c7" stroke-width="2" />
        <polyline points="14,92 52,82 90,94 128,80 166,92" fill="none" stroke="#f472b6" stroke-width="2" />
        <path d="M 186 88 L 210 78 H 236 V 94 Z" fill="#06b6d4" stroke="#cffafe" stroke-width="1.5" />
      </svg>
    </div>

    <div class="card">
      <h2>3. Inner Scroll (overflow: auto)</h2>
      <div class="scroll-box" id="inner-scroller">
        <div class="scroll-item">Scroll Line 01 — 마우스 휠로 내부 스크롤</div>
        <div class="scroll-item">Scroll Line 02 — Clip + Per-Node Offset</div>
        <div class="scroll-item">Scroll Line 03 — Zero Full DOM Reparse</div>
        <div class="scroll-item">Scroll Line 04 — Smooth Clamped Thumb</div>
        <div class="scroll-item">Scroll Line 05 — Modern CSS Engine</div>
        <div class="scroll-item">Scroll Line 06 — GPU SDF Instanced Pipeline</div>
        <div class="scroll-item">Scroll Line 07 — CSS Grid + calc() Layout</div>
        <div class="scroll-item">Scroll Line 08 — Inline SVG Primitives</div>
        <div class="scroll-item">Scroll Line 09 — :checked &amp; Interactive Forms</div>
        <div class="scroll-item">Scroll Line 10 — End of Scroll Container</div>
      </div>
    </div>

    <div class="card-wide">
      <h2>4. Interactive Form Controls (Checkbox, Radio, Select)</h2>
      <form id="lab-form" action="uranium://search" method="GET">
        <div class="form-grid">
          <input class="text-in" type="text" name="q" value="lab" placeholder="검색어 입력..." />
          <label><input type="checkbox" name="grid" value="on" checked /> Grid</label>
          <label><input type="checkbox" name="svg" value="on" /> SVG</label>
          <label><input type="radio" name="theme" value="dark" checked /> Dark</label>
          <label><input type="radio" name="theme" value="light" /> Light</label>
          <select name="mode">
            <option value="fast">Fast</option>
            <option value="ultra">Ultra</option>
            <option value="turbo">Turbo</option>
          </select>
          <button class="submit-btn" type="submit">폼 제출 (Submit)</button>
        </div>
      </form>
      <div class="hint">체크박스/라디오/셀렉트를 클릭하여 상태를 전환한 뒤 제출하면 uranium://search 에서 모든 파라미터를 확인할 수 있습니다.</div>
    </div>

    <div class="card">
      <h2>5. GPU Effects Pipeline</h2>
      <p><b>box-shadow</b>: soft SDF rounded falloff</p>
      <p><b>linear-gradient</b>: directional SDF corner mask</p>
      <p><b>SVG</b>: clipped anti-aliased vector shapes</p>
    </div>
  </div>
</body>
</html>"##;
