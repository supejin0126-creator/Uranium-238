const BUILTIN_ASYNC_HELPER_JS: &str = r##"// Built-in helper script loaded cleanly via <script src="uranium://async-helper.js">
window.__uraniumAsyncHelperReady = true;
window.__uraniumScriptOrder = window.__uraniumScriptOrder || [];
window.__uraniumScriptOrder.push("sync-ext");

function formatAsyncStat(label, value) {
  return label + ": " + String(value);
}

function recordOrderStage(stage) {
  window.__uraniumScriptOrder = window.__uraniumScriptOrder || [];
  window.__uraniumScriptOrder.push(stage);
}
"##;

fn build_async_stats_json() -> String {
    r#"{"engine":"Uranium-238 Async Rust JS VM","version":"0.4","features":["Promise","async/await","fetch","setTimeout","setInterval","requestAnimationFrame"],"targets":{"bench100kMs":68,"bench1mMs":650,"hoverUs":5},"status":"operational"}"#.to_string()
}

pub(super) fn async_lab_resource(key: &str) -> Option<(String, &'static str)> {
    match key {
        "async-lab" => Some((BUILTIN_ASYNC_LAB_HTML.to_string(), "text/html; charset=utf-8")),
        "async-helper.js" => Some((
            BUILTIN_ASYNC_HELPER_JS.to_string(),
            "application/javascript; charset=utf-8",
        )),
        "api/stats.json" => Some((build_async_stats_json(), "application/json; charset=utf-8")),
        _ => None,
    }
}

const BUILTIN_ASYNC_LAB_HTML: &str = r##"<!DOCTYPE html>
<html>
<head>
  <title>Uranium-238 Async JS Lab — Promise, async/await, fetch(), Timers &amp; &lt;script src&gt;</title>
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
      padding: 24px;
      font-size: 14px;
    }
    .hero {
      background: linear-gradient(135deg, #0f172a, #172554);
      border: 1px solid var(--accent);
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
    .ok-text { color: var(--green); font-weight: bold; }
    .bar-track {
      background-color: #0f172a;
      border: 1px solid #334155;
      border-radius: 6px;
      height: 16px;
      width: 100%;
      margin: 10px 0;
      overflow: hidden;
    }
    .bar-fill {
      background-color: #38bdf8;
      height: 16px;
      width: 24px;
    }
    .spacer-card {
      background-color: var(--surface);
      border: 1px solid var(--border);
      border-radius: 10px;
      padding: 18px;
      margin-top: 420px;
      min-height: 220px;
    }
  </style>
  <script src="uranium://async-helper.js"></script>
</head>
<body>
  <div class="hero">
    <h1>Uranium-238 Async JavaScript Lab (Promise · async/await · fetch · rAF)</h1>
    <p class="sub">Zero-Crate Async JS Event Loop: Microtasks, Timers, requestAnimationFrame, NetWorkerPool Fetch &amp; Ordered &lt;script src&gt;</p>
    <div class="nav">
      <a href="uranium://welcome">홈으로 (Welcome)</a>
      <a href="uranium://js-lab">JS 엔진 랩 (JS Lab)</a>
      <a href="uranium://motion-lab">모션 랩 (Motion Lab)</a>
      <a href="uranium://lab">CSS 랩 (CSS Lab)</a>
      <a href="uranium://storage">저장소 (Storage)</a>
    </div>
  </div>

  <div class="grid">
    <div class="card">
      <h2>1. &lt;script src&gt; Order &amp; DOMContentLoaded</h2>
      <div id="script-order-out" class="out-box">Pending scripts...</div>
      <div id="dcl-out" class="out-box">DOMContentLoaded: waiting</div>
    </div>

    <div class="card">
      <h2>2. async / await + fetch() + Promise.all</h2>
      <div class="btn-row">
        <button id="btn-fetch-stats" type="button">Refetch Stats JSON</button>
      </div>
      <div id="fetch-out" class="out-box">Fetching uranium://api/stats.json ...</div>
    </div>

    <div class="card">
      <h2>3. setTimeout / setInterval / requestAnimationFrame</h2>
      <div class="btn-row">
        <button id="btn-toggle-anim" type="button">Pause / Resume rAF</button>
        <button id="btn-timeout-burst" class="btn-muted" type="button">Schedule setTimeout(40ms)</button>
      </div>
      <div class="bar-track"><div id="raf-bar" class="bar-fill"></div></div>
      <div id="timer-out" class="out-box">rAF frames: 0 · timeout: idle</div>
    </div>

    <div class="card">
      <h2>4. getBoundingClientRect() &amp; window.scrollTo()</h2>
      <div class="btn-row">
        <button id="btn-measure-rect" type="button">Measure Hero Rect</button>
        <button id="btn-scroll-down" type="button">Scroll to Anchor</button>
        <button id="btn-scroll-top" class="btn-muted" type="button">Scroll Top</button>
      </div>
      <div id="rect-out" class="out-box">Click Measure Hero Rect to inspect geometry</div>
    </div>
  </div>

  <div id="scroll-target" class="spacer-card">
    <h2>Scroll Target Section</h2>
    <p>Target reached via scrollIntoView() / window.scrollTo().</p>
  </div>

  <script>
    recordOrderStage("inline-1");

    let animRunning = true;
    let rafFrames = 0;
    let barWidth = 24;

    document.addEventListener("DOMContentLoaded", () => {
      recordOrderStage("dcl");
      document.getElementById("dcl-out").textContent = "DOMContentLoaded: fired (order=" + window.__uraniumScriptOrder.join(">") + ")";
    });

    async function loadStats() {
      const outEl = document.getElementById("fetch-out");
      try {
        const res = await fetch("uranium://api/stats.json");
        const data = await res.json();
        const combined = await Promise.all([
          Promise.resolve(formatAsyncStat("Engine", data.engine)),
          Promise.resolve(formatAsyncStat("Status", data.status)),
          Promise.resolve(formatAsyncStat("1M Target", data.targets.bench1mMs + "ms"))
        ]);
        outEl.textContent = combined.join(" | ");
        outEl.classList.add("ok-text");
        console.log("async-lab fetch loaded", data.engine);
      } catch (err) {
        outEl.textContent = "Fetch error: " + String(err);
      }
    }

    function stepAnimation() {
      if (!animRunning) {
        return;
      }
      rafFrames = rafFrames + 1;
      barWidth = 24 + ((rafFrames * 28) % 360);
      document.getElementById("raf-bar").style.width = barWidth + "px";
      document.getElementById("timer-out").textContent =
        "rAF frames: " + rafFrames + " · width: " + barWidth + "px";
      if (rafFrames < 120) {
        requestAnimationFrame(stepAnimation);
      }
    }

    document.getElementById("btn-fetch-stats").addEventListener("click", () => {
      loadStats();
    });

    document.getElementById("btn-toggle-anim").addEventListener("click", () => {
      animRunning = !animRunning;
      if (animRunning) {
        requestAnimationFrame(stepAnimation);
      }
    });

    document.getElementById("btn-timeout-burst").addEventListener("click", () => {
      setTimeout(() => {
        document.getElementById("timer-out").textContent =
          "rAF frames: " + rafFrames + " · setTimeout fired!";
      }, 40);
    });

    document.getElementById("btn-measure-rect").addEventListener("click", () => {
      const r = document.getElementById("scroll-target").getBoundingClientRect();
      document.getElementById("rect-out").textContent =
        "target rect x=" + Math.round(r.x) + " y=" + Math.round(r.y) + " w=" + Math.round(r.width) + " h=" + Math.round(r.height);
    });

    document.getElementById("btn-scroll-down").addEventListener("click", () => {
      document.getElementById("scroll-target").scrollIntoView();
    });

    document.getElementById("btn-scroll-top").addEventListener("click", () => {
      window.scrollTo(0, 0);
    });

    document.getElementById("script-order-out").textContent =
      "Helper loaded=" + Boolean(window.__uraniumAsyncHelperReady) + " | Order=" + window.__uraniumScriptOrder.join(">");

    loadStats();
    requestAnimationFrame(stepAnimation);
  </script>
</body>
</html>"##;
