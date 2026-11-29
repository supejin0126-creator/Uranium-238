pub(super) const BUILTIN_JS_LAB_HTML: &str = r##"<!DOCTYPE html>
<html>
<head>
  <title>Uranium-238 JS Engine Lab — Custom VM, DOM Events, WebStorage &amp; Console</title>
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
      background: linear-gradient(135deg, #111c33, #1e1b4b);
      border: 1px solid var(--accent);
      border-radius: 12px;
      padding: 20px 24px;
      margin-bottom: 18px;
    }
    h1 {
      margin: 0 0 6px 0;
      font-size: 22px;
      color: #f8fafc;
    }
    .sub {
      color: var(--muted);
      margin: 0 0 12px 0;
    }
    .nav {
      display: flex;
      gap: 10px;
    }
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
    }
    .card {
      background-color: var(--surface);
      border: 1px solid var(--border);
      border-radius: 10px;
      padding: 18px;
    }
    h2 {
      margin: 0 0 10px 0;
      font-size: 17px;
      color: var(--accent);
    }
    .counter-box {
      display: flex;
      align-items: center;
      gap: 12px;
      margin: 12px 0;
    }
    .count-num {
      font-size: 28px;
      font-weight: bold;
      color: #38bdf8;
      padding: 6px 16px;
      background-color: #0f172a;
      border: 1px solid var(--border);
      border-radius: 8px;
    }
    button {
      background-color: #2563eb;
      color: #ffffff;
      border: 0;
      border-radius: 6px;
      padding: 8px 14px;
      font-size: 13px;
      font-weight: bold;
    }
    .btn-muted {
      background-color: #334155;
    }
    .todo-form {
      display: flex;
      gap: 8px;
      margin-bottom: 12px;
    }
    input[type="text"] {
      background-color: #0f172a;
      color: #f8fafc;
      border: 1px solid var(--border);
      border-radius: 6px;
      padding: 7px 10px;
      width: 220px;
    }
    .filter-row {
      display: flex;
      gap: 8px;
      margin-bottom: 10px;
    }
    .todo-item {
      padding: 8px 10px;
      background-color: #0f172a;
      border: 1px solid #1e293b;
      border-radius: 6px;
      margin-bottom: 6px;
      color: #e2e8f0;
    }
    .todo-done {
      color: #64748b;
    }
    .hidden {
      display: none;
    }
    .status-line {
      color: var(--green);
      font-size: 12px;
      margin-top: 8px;
    }
  </style>
</head>
<body>
  <div class="hero">
    <h1>Uranium-238 Custom JavaScript Engine Lab (Zero-Crate Rust VM)</h1>
    <p class="sub">Step-bounded JS Interpreter (100k steps cap) · Live DOM &amp; Style Mutation · Event Bubbling · localStorage · F12 Console REPL</p>
    <div class="nav">
      <a href="uranium://welcome">홈으로 (Welcome)</a>
      <a href="uranium://lab">CSS 랩 (CSS Lab)</a>
      <a href="uranium://async-lab">비동기 JS 랩 (Async Lab)</a>
      <a href="uranium://bench">벤치마크 (Bench)</a>
      <a href="uranium://storage">저장소 (Storage)</a>
    </div>
  </div>

  <div class="grid">
    <div class="card">
      <h2>1. Interactive Reactive Counter</h2>
      <p>Click buttons or inspect logs in F12 DevTools Console.</p>
      <div class="counter-box">
        <button id="btn-dec" type="button">-1</button>
        <span id="count-val" class="count-num">0</span>
        <button id="btn-inc" type="button">+1</button>
        <button id="btn-reset" class="btn-muted" type="button">Reset</button>
      </div>
      <div id="counter-status" class="status-line">Ready (count = 0)</div>
    </div>

    <div class="card">
      <h2>2. Dynamic Todo List (DOM + localStorage + Filter)</h2>
      <form id="todo-form" class="todo-form" action="uranium://js-lab">
        <input id="todo-input" type="text" name="task" placeholder="새 할 일 입력 (Add task)..." />
        <button id="todo-add" type="submit">추가 (Add)</button>
      </form>
      <div class="filter-row">
        <button id="filter-all" type="button">All</button>
        <button id="filter-active" class="btn-muted" type="button">Active</button>
        <button id="filter-done" class="btn-muted" type="button">Done</button>
      </div>
      <div id="todo-list"></div>
      <div id="todo-stats" class="status-line">0 items</div>
    </div>
  </div>

  <script>
    console.info("uranium://js-lab initialized");

    let count = 0;
    const countEl = document.getElementById("count-val");
    const statusEl = document.getElementById("counter-status");

    function updateCounter(delta, reset) {
      if (reset) {
        count = 0;
      } else {
        count = count + delta;
      }
      countEl.textContent = String(count);
      if (count > 0) {
        countEl.style.color = "#10b981";
      } else if (count < 0) {
        countEl.style.color = "#f87171";
      } else {
        countEl.style.color = "#38bdf8";
      }
      statusEl.textContent = "Updated count = " + count;
      localStorage.setItem("js_lab_count", String(count));
      console.log("counter updated:", count);
    }

    const savedCount = localStorage.getItem("js_lab_count");
    if (savedCount !== null) {
      const parsed = parseInt(savedCount, 10);
      if (!isNaN(parsed)) {
        count = parsed;
        countEl.textContent = String(count);
      }
    }

    document.getElementById("btn-inc").addEventListener("click", () => updateCounter(1, false));
    document.getElementById("btn-dec").addEventListener("click", () => updateCounter(-1, false));
    document.getElementById("btn-reset").addEventListener("click", () => updateCounter(0, true));

    let todos = [
      { text: "Arena DOM zero-copy parse", done: true },
      { text: "Step-bounded custom JS VM", done: false }
    ];
    const savedTodos = localStorage.getItem("js_lab_todos");
    if (savedTodos !== null) {
      try {
        const parsedTodos = JSON.parse(savedTodos);
        if (parsedTodos && parsedTodos.length >= 0) {
          todos = parsedTodos;
        }
      } catch (e) {
        console.warn("todo parse fallback", e);
      }
    }

    let currentFilter = "all";
    const listEl = document.getElementById("todo-list");
    const statsEl = document.getElementById("todo-stats");

    function renderTodos() {
      listEl.innerHTML = "";
      let visible = 0;
      for (let i = 0; i < todos.length; i++) {
        const item = todos[i];
        const row = document.createElement("div");
        row.classList.add("todo-item");
        if (item.done) {
          row.classList.add("todo-done");
        }
        const matchFilter =
          currentFilter === "all" ||
          (currentFilter === "active" && !item.done) ||
          (currentFilter === "done" && item.done);
        if (!matchFilter) {
          row.classList.add("hidden");
        } else {
          visible = visible + 1;
        }
        row.textContent = (item.done ? "[x] " : "[ ] ") + item.text;
        row.addEventListener("click", () => {
          item.done = !item.done;
          localStorage.setItem("js_lab_todos", JSON.stringify(todos));
          renderTodos();
        });
        listEl.appendChild(row);
      }
      statsEl.textContent = visible + " / " + todos.length + " tasks shown (filter: " + currentFilter + ")";
    }

    document.getElementById("todo-form").addEventListener("submit", (ev) => {
      ev.preventDefault();
      const input = document.getElementById("todo-input");
      const val = input.value.trim();
      if (val.length > 0) {
        todos.push({ text: val, done: false });
        input.value = "";
        localStorage.setItem("js_lab_todos", JSON.stringify(todos));
        console.log("added todo:", val);
        renderTodos();
      }
    });

    document.getElementById("filter-all").addEventListener("click", () => {
      currentFilter = "all";
      renderTodos();
    });
    document.getElementById("filter-active").addEventListener("click", () => {
      currentFilter = "active";
      renderTodos();
    });
    document.getElementById("filter-done").addEventListener("click", () => {
      currentFilter = "done";
      renderTodos();
    });

    renderTodos();
  </script>
</body>
</html>"##;
