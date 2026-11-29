pub(super) const BUILTIN_MOTION_LAB_HTML: &str = r##"<!DOCTYPE html>
<html>
<head>
  <title>Uranium-238 Motion Lab — CSS transform, transition, @keyframes &amp; position: sticky</title>
  <style>
    :root {
      --bg: #0b1120;
      --surface: #111c33;
      --border: #334155;
      --accent: #38bdf8;
      --green: #10b981;
      --text: #e2e8f0;
      --muted: #94a3b8;
    }
    body {
      background-color: var(--bg);
      color: var(--text);
      margin: 0;
      padding: 0 24px 32px 24px;
      font-size: 14px;
    }
    .sticky-header {
      position: sticky;
      top: 0;
      background-color: #0f172a;
      border: 1px solid var(--accent);
      border-radius: 10px;
      padding: 12px 18px;
      margin-top: 16px;
      margin-bottom: 18px;
      display: flex;
      justify-content: space-between;
      align-items: center;
      gap: 12px;
      z-index: 20;
    }
    .sticky-title {
      font-size: 15px;
      font-weight: bold;
      color: #f8fafc;
    }
    .sticky-controls {
      display: flex;
      align-items: center;
      gap: 10px;
    }
    .sticky-status {
      color: #7dd3fc;
      font-size: 13px;
      font-weight: bold;
    }
    .hero {
      background: linear-gradient(135deg, #0f172a, #1e1b4b);
      border: 1px solid var(--border);
      border-radius: 12px;
      padding: 20px 24px;
      margin-bottom: 18px;
    }
    h1 { margin: 0 0 6px 0; font-size: 22px; color: #f8fafc; }
    .sub { color: var(--muted); margin: 0 0 12px 0; }
    .nav { display: flex; gap: 10px; flex-wrap: wrap; }
    .nav a {
      background-color: #1e293b;
      color: var(--accent);
      border: 1px solid var(--border);
      padding: 6px 12px;
      border-radius: 6px;
      font-weight: bold;
    }
    .grid {
      display: grid;
      grid-template-columns: repeat(2, 1fr);
      gap: 16px;
      margin-bottom: 18px;
    }
    .card {
      background-color: var(--surface);
      border: 1px solid var(--border);
      border-radius: 10px;
      padding: 18px;
    }
    h2 { margin: 0 0 10px 0; font-size: 16px; color: var(--accent); }
    button {
      background-color: #2563eb;
      color: #ffffff;
      border: 0;
      border-radius: 6px;
      padding: 8px 14px;
      font-size: 13px;
      font-weight: bold;
    }
    .btn-muted { background-color: #334155; }
    .btn-row { display: flex; gap: 8px; flex-wrap: wrap; margin: 10px 0; }
    .out-box {
      background-color: #0f172a;
      border: 1px solid #1e293b;
      border-radius: 6px;
      padding: 10px;
      font-size: 13px;
      color: #cbd5e1;
      margin-top: 8px;
    }
    @keyframes spin360 {
      from { transform: rotate(0deg); }
      to { transform: rotate(360deg); }
    }
    @keyframes pulseBadge {
      0% { transform: scale(1); opacity: 0.72; }
      50% { transform: scale(1.08); opacity: 1; }
      100% { transform: scale(1); opacity: 0.72; }
    }
    @keyframes slideBar {
      from { transform: translateX(0px); }
      to { transform: translateX(220px); }
    }
    .anim-stage {
      display: flex;
      align-items: center;
      gap: 18px;
      padding: 12px;
      background-color: #0f172a;
      border-radius: 8px;
      margin: 10px 0;
    }
    .spinner {
      width: 42px;
      height: 42px;
      background-color: #38bdf8;
      border: 4px solid #f8fafc;
      border-radius: 8px;
      animation: spin360 1.6s linear infinite;
    }
    .pulse-badge {
      background-color: #10b981;
      color: #042f2e;
      padding: 6px 12px;
      border-radius: 999px;
      font-weight: bold;
      animation: pulseBadge 1.2s ease-in-out infinite;
    }
    .slide-track {
      background-color: #0f172a;
      border: 1px solid #1e293b;
      border-radius: 8px;
      padding: 8px;
      margin: 8px 0;
      height: 28px;
    }
    .slide-pill {
      width: 96px;
      height: 26px;
      background-color: #8b5cf6;
      color: #ffffff;
      border-radius: 6px;
      padding: 4px 10px;
      font-size: 12px;
      font-weight: bold;
      animation: slideBar 1.4s ease-in-out infinite alternate;
    }
    .hover-card {
      background-color: #1e293b;
      border: 1px solid #475569;
      border-radius: 10px;
      padding: 16px;
      margin: 10px 0;
      transition: transform 0.2s ease-out, background-color 0.2s ease;
    }
    .hover-card:hover {
      transform: translateY(-4px) scale(1.03);
      background-color: #1d4ed8;
    }
    .dynamic-box {
      background-color: #164e63;
      border: 1px solid #22d3ee;
      border-radius: 8px;
      padding: 14px;
      margin: 12px 0;
      transition: transform 0.25s ease-in-out;
    }
    .tall-section {
      background-color: var(--surface);
      border: 1px solid var(--border);
      border-radius: 10px;
      padding: 20px;
      margin-top: 18px;
      min-height: 260px;
    }
  </style>
</head>
<body>
  <div id="sticky-bar" class="sticky-header">
    <span class="sticky-title">Sticky Header · CSS Compositor Motion Lab (60fps)</span>
    <div class="sticky-controls">
      <span id="sticky-out" class="sticky-status">Sticky: ready</span>
      <button id="btn-sticky-ping" type="button">Sticky Quick Action</button>
    </div>
  </div>

  <div class="hero">
    <h1>Uranium-238 Motion &amp; 60fps GPU Compositor Lab</h1>
    <p class="sub">Zero-Relayout CSS transform, transition, @keyframes, position: sticky &amp; Smooth 60fps Affine Quad Shader</p>
    <div class="nav">
      <a href="uranium://welcome">홈으로 (Welcome)</a>
      <a href="uranium://async-lab">비동기 JS 랩 (Async Lab)</a>
      <a href="uranium://js-lab">JS 엔진 랩 (JS Lab)</a>
      <a href="uranium://lab">CSS 랩 (CSS Lab)</a>
    </div>
  </div>

  <div class="grid">
    <div class="card">
      <h2>1. @keyframes Spinner, Pulse &amp; Alternate Bar</h2>
      <div class="anim-stage">
        <div id="motion-spinner" class="spinner"></div>
        <div id="motion-pulse" class="pulse-badge">60FPS GPU</div>
      </div>
      <div class="slide-track">
        <div id="motion-slide" class="slide-pill">ALTERNATE</div>
      </div>
      <div class="btn-row">
        <button id="btn-toggle-motion" type="button">Pause / Resume Motion</button>
      </div>
      <div id="motion-status" class="out-box">Motion State: running</div>
    </div>

    <div class="card">
      <h2>2. Hover transition &amp; Dynamic transform</h2>
      <div id="hover-demo" class="hover-card">
        Hover Over Me -> translateY(-4px) scale(1.03)
      </div>
      <div id="dynamic-box" class="dynamic-box">
        Dynamic Transform Target
      </div>
      <div class="btn-row">
        <button id="btn-transform-card" class="btn-muted" type="button">Cycle Dynamic Transform</button>
      </div>
      <div id="transform-out" class="out-box">Transform: none</div>
    </div>
  </div>

  <div class="tall-section">
    <h2>3. Sticky Scroll Section A — Clamping &amp; Hit-Test</h2>
    <p>Scroll down with mouse wheel to engage smooth scrolling while the sticky header remains pinned at top: 0.</p>
  </div>

  <div class="tall-section">
    <h2>4. Sticky Scroll Section B — Transformed Quad Bounds</h2>
    <p>Transformed quads keep crisp SDF anti-aliasing in local coordinates while rotated corners update scissor &amp; clip bounds.</p>
  </div>

  <div class="tall-section">
    <h2>5. Sticky Scroll Section C — Zero Static Overhead</h2>
    <p>Pages without transform, transition, @keyframes, or sticky execute zero extra animation ticks and use identity GPU instances.</p>
  </div>

  <script>
    let paused = false;
    let stickyClicks = 0;
    let xformIdx = 0;
    const xforms = [
      "none",
      "rotate(12deg) scale(1.05)",
      "translateX(36px) skewX(-6deg)"
    ];

    document.getElementById("btn-toggle-motion").addEventListener("click", () => {
      paused = !paused;
      const state = paused ? "paused" : "running";
      document.getElementById("motion-spinner").style.animationPlayState = state;
      document.getElementById("motion-pulse").style.animationPlayState = state;
      document.getElementById("motion-slide").style.animationPlayState = state;
      document.getElementById("motion-status").textContent = "Motion State: " + state;
    });

    document.getElementById("btn-transform-card").addEventListener("click", () => {
      xformIdx = (xformIdx + 1) % xforms.length;
      const next = xforms[xformIdx];
      document.getElementById("dynamic-box").style.transform = next;
      document.getElementById("transform-out").textContent = "Transform: " + next;
    });

    document.getElementById("btn-sticky-ping").addEventListener("click", () => {
      stickyClicks = stickyClicks + 1;
      document.getElementById("sticky-out").textContent = "Sticky: clicked " + stickyClicks;
    });
  </script>
</body>
</html>"##;
