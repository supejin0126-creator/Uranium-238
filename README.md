<div align="center">

# Uranium-238

**A web browser engine written from scratch in Rust, with no Chromium, WebKit or V8.** Run it as a GPU desktop browser, or with `--mcp` so an AI agent can drive it.

[![Rust](https://img.shields.io/badge/Rust-Edition%202021-orange?logo=rust)](https://www.rust-lang.org/)
[![Unsafe](https://img.shields.io/badge/unsafe-0%20in%20src%2F-brightgreen)](#engineering-invariants)
[![MCP](https://img.shields.io/badge/MCP-JSON--RPC%202.0-purple)](./SKILL.md)
[![Tests](https://img.shields.io/badge/tests-220%20passed-brightgreen)](#development--verification)

**English** · [한국어](./README_Ko.md) · [MCP Skill Guide (`SKILL.md`)](./SKILL.md)

![Uranium-238 rendering its demo page with CSS Grid, SVG shapes and form controls](docs/screenshot.png)

<sub>A real capture of `uranium://lab` running on Linux</sub>

</div>


---

## Quick Start

```bash
git clone https://github.com/supejin0126-creator/Uranium-238.git
cd Uranium-238

# Build release binary
cargo build --release

# Launch GUI browser (default: uranium://welcome)
cargo run --release

# Open the live interactive JS+DOM+Float+WebFont stress benchmark in GUI
cargo run --release -- uranium://js-bench

# Run headless benchmarks
cargo run --release -- --headless-bench
cargo run --release -- --bench-1m --iters 5
```

You need Rust. Build, tests and the GUI were checked on Linux. Fonts are looked up from Windows system paths first.

> On Ubuntu, if Korean text shows as boxes, copy `NotoSansCJK-Regular.ttc` to `/usr/share/fonts/truetype/noto/`. The code does not yet look in `opentype/noto/`. There are no macOS system font paths yet.

<details>
<summary>Built-in <code>uranium://</code> Pages &amp; CLI Flags</summary>

| URL / Flag | Description |
| :--- | :--- |
| `uranium://welcome` | Start portal and omnibox search hub |
| `uranium://js-bench` | Live GUI stress benchmark (`class`/`Map`/`Set`, `async/await`, `querySelectorAll`, `float`, `@font-face`, `@keyframes`, FPS & stage ms HUD) |
| `uranium://lab` | CSS Grid, `calc()`, SVG, gradients, shadows, and form controls |
| `uranium://js-lab` | Synchronous JS VM, DOM events, `localStorage`, and Console REPL |
| `uranium://async-lab` | `Promise`, `async`/`await`, `fetch()`, and `requestAnimationFrame` |
| `uranium://motion-lab` | CSS `transform`, `transition`, `@keyframes`, and `position: sticky` |
| `uranium://bench`, `uranium://bench-100k`, `uranium://bench-1m` | Small, 100k-node, and 1M-node DOM stress benchmarks |
| `uranium://bookmarks`, `uranium://history`, `uranium://downloads`, `uranium://storage` | Built-in browser management views |
| `uranium://arch`, `view-source:<url>` | Architecture view and source viewer |
| `--mcp` | Run JSON-RPC 2.0 MCP server on `stdin`/`stdout` |
| `--headless-bench`, `--bench-100k`, `--bench-1m`, `--dump-layout [URL]` | Headless benchmarking and layout tree inspection |

</details>

---

## Connect an AI agent (MCP)

Register it with any stdio MCP client, such as Claude Desktop, Cursor or Antigravity.

```json
{
  "mcpServers": {
    "uranium-238": {
      "command": "/path/to/Uranium-238/target/release/uranium-238",
      "args": ["--mcp"]
    }
  }
}
```

There are six tools: `browser_navigate`, `browser_snapshot`, `browser_click`, `browser_type`, `browser_eval` and `browser_metrics`. Full schemas are in [SKILL.md](./SKILL.md).

You can also try it from a terminal with no client. Save this as `session.jsonl`. It types a todo, clicks Add and counts the items.

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"browser_navigate","arguments":{"url":"uranium://js-lab"}}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"browser_type","arguments":{"selector_or_id":"#todo-input","text":"Ship MCP"}}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"browser_click","arguments":{"selector_or_id":"#todo-add"}}}
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"browser_eval","arguments":{"js_code":"document.querySelectorAll('.todo-item').length"}}}
```

```bash
./target/release/uranium-238 --mcp < session.jsonl
```

On a first run, the last response holds the item count `"3"` and the console log `added todo: Ship MCP`.

---

## Key Features

- **Pure-Rust Rendering Engine (`src/engine/`)**
  - Arena-allocated DOM (`DomTree`), SWAR byte-scanning & `std::thread::scope` parallel `<body>` chunk HTML5 parser, and `O(#controls)` form initialization.
  - CSS3 cascade: `@media` (including Level 4 range queries like `(width >= 768px)`), `!important` priority, `@layer`, `@supports`, `:is()`/`:where()`/`:not()`, `[attr^=|*=|$=|~=| |=]`, nested `var(--name, fallback)`, 8-byte interned `calc()`/`min()`/`max()`/`clamp()`, `@font-face`, `transform`/`transition`/`@keyframes`, and `position: sticky`.
  - Multi-threaded style resolution with FNV-1a indexing, `Arc` copy-on-write `ComputedStyle`, and worker-local style sharing cache.
  - Block, Inline, `float`/`clear` (BFC), Flex, Grid (`repeat`, `minmax`, `auto`, `fr`), Table, SVG, and Form layout with viewport-culled display lists and lazy dirty-bit incremental updates.
- **Custom ES6+ JavaScript VM (`src/engine/js/`)**
  - `class`/`extends`, `Map`/`Set`, destructuring, spread, closures, `Promise`/`async`·`await`, microtask/timer/rAF scheduler, `fetch()`, DOM & event bubbling, `localStorage`/`sessionStorage`, and DevTools Console REPL.
  - Bounded execution caps (`MAX_JS_STEPS = 100_000`, `MAX_JS_CALL_DEPTH = 64`) prevent runaway scripts.
- **GPU Desktop Shell & Caching (`src/gpu/`, `src/font/`, `src/net/`, `src/shell/`, `src/storage/`)**
  - `wgpu` instanced SDF + image/text batch renderer with `fontdue` R8 glyph atlas and dynamic TTF/OTF `@font-face` loading.
  - Multi-tab UI, smart omnibox, bookmarks bar, history, downloads, reader mode, find-in-page, zoom, session restore, and F12 DevTools (`Elements`, `Network`, `Storage`, `Console`).
  - Thread-safe in-memory HTTP LRU cache (`Cache-Control`, `ETag`/`If-None-Match`, `Last-Modified`/`If-Modified-Since`, `304`, cookie-fingerprint isolation) and per-tab BFCache for instant Back/Forward navigation.
- **Headless `--mcp` AI Agent Server (`src/mcp/`, [SKILL.md](./SKILL.md))**
  - Zero-dependency JSON-RPC 2.0 stdio server supporting both newline-delimited JSON and `Content-Length` framing.
  - Built-in agent tools: `browser_navigate`, `browser_snapshot`, `browser_click`, `browser_type`, `browser_eval`, `browser_metrics`.

---

## Current limits

- This is an experimental v0.1.0 engine. Do not expect every real website to render correctly.
- JavaScript runs on a custom VM, capped at 100,000 steps and a call depth of 64.

---

## Benchmarks

Measured with `cargo run --release` on `1280x800`:

| Benchmark | DOM Nodes | Boxes / Display Cmds | Avg Engine Time | Breakdown / Notes |
| :--- | ---: | ---: | ---: | :--- |
| `uranium://arch` | `107` | `40` / `59` | **`141.9 us`** | `min 89 us` (50 iters) |
| `uranium://welcome` | `210` | `71` / `161` | **`304.3 us`** | `min 207 us` (50 iters) |
| `uranium://bench` | `610` | `200` / `395` | **`1.30 ms`** | `min 963 us` (50 iters) |
| `uranium://bench-100k` | `100,071` | `46,909` / `89,125` | **`29.0 ms`** | `min 26.8 ms` (5 iters) · Incr Hover `7 us` |
| `uranium://bench-1m` (`--headless-bench`) | `1,000,359` | `468,919` / `890,944` | **`225.6 ms`** | HTML `92.9 ms` · Style `18.2 ms` · Layout `77.8 ms` · DL `22.3 ms` |
| `uranium://bench-1m` (`--bench-1m --iters 5`) | `1,000,359` | `468,919` / `890,944` | **`247.2 ms`** | `min 235.8 ms` · VP Culled `320 cmds (230 us)` · Incr Hover `10 us` |

The machine used for this table is `TODO: CPU / GPU / OS`. Results depend heavily on hardware: on a 2-core Linux cloud VM, `--bench-1m --iters 5` averaged about 596 ms. These are not comparisons with other browser engines.

---

## Architecture

```mermaid
flowchart LR
    Net["NetWorkerPool<br/>HTTP LRU Cache · Cookies · SVG"] --> HTML["Parallel HTML5 Parser<br/>SWAR · Arena DomTree"]
    HTML --> CSS["CSS3 & Style<br/>@media L4 · !important · CalcId · FNV Cache"]
    HTML --> JS["Custom ES6+ JS VM<br/>class · Map/Set · async/await · fetch"]
    JS <--> HTML
    CSS --> Layout["Parallel Layout<br/>Block · Inline · Float · Flex · Grid · SVG"]
    Layout --> DL["Viewport-Culled DisplayList<br/>MotionRuntime · DirtyTracker"]
    DL --> GPU["wgpu GPU Shell<br/>SDF Batch · fontdue Atlas · BFCache · DevTools"]
    Layout --> MCP["--mcp JSON-RPC 2.0 Server<br/>navigate · snapshot · click · type · eval · metrics"]
```

---

## Project Layout

```text
src/
├── engine/    # HTML5, CSS3, Style, Layout, DisplayList, Motion, ES6+ JS VM
├── font/      # fontdue R8 atlas, thread-safe TextMeasurer, @font-face loader
├── gpu/       # wgpu instanced SDF & text/image batch renderer + WGSL shader
├── mcp/       # Zero-dep JSON-RPC 2.0 stdio MCP server & browser agent tools
├── net/       # Multi-threaded fetch pool, HTTP LRU cache, SVG rasterizer, built-ins
├── shell/     # Multi-tab UI, BFCache, navigation, input, F12 DevTools
├── storage/   # Persistent bookmarks, history, RFC 6265 cookies, WebStorage, sessions
├── cli.rs     # Headless benchmark & layout dump runner
└── main.rs    # GUI & CLI entry point
```

---

## Engineering Invariants

- **`0 unsafe` in `src/`** — pure safe Rust across the entire engine, GPU wrapper, VM, and MCP server.
- **9 direct crates only** — `winit`, `wgpu`, `pollster`, `bytemuck`, `fontdue`, `ureq`, `image`, `arboard`, `encoding_rs` (parallelism uses `std::thread::scope` only).
- **Strict modularity** — every `.rs` and `.wgsl` file stays `<= 650` lines.
- **Security boundaries** — `http(s)://` origins cannot navigate to or load `uranium://`, `file://`, or direct `data:` targets; `POST`, `Cache-Control: no-store`, and `Set-Cookie` responses are never cached; HTTP cache keys isolate by `(canonical_url, cookie_fingerprint)`.

---

## Development & Verification

```bash
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

Verified baseline: `0` clippy warnings · **`220 passed, 0 failed, 0 ignored`** (`118` unit + `102` integration across `20` suites).

---

## License

Licensed under the [GNU General Public License v3.0](LICENSE).

---

If a small browser engine that agents can drive sounds interesting, a star helps others find it.
