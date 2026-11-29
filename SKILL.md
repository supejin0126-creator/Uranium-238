---
name: twfwb-mcp
description: Run tWFWB (the World Fastest Web Browser) in headless MCP (`--mcp`) JSON-RPC 2.0 stdio server mode so AI agents can navigate URLs, inspect semantic/interactive DOM snapshots, click/type/submit forms, evaluate ES6+ JavaScript, and measure microsecond engine metrics.
---

# tWFWB MCP Agent Server (`--mcp`)

`twfwb` is a pure-Rust custom browser engine (`0 unsafe`, zero external runtime binaries) that exposes a standard **Model Context Protocol (MCP)** JSON-RPC 2.0 server over `stdin`/`stdout` via `--mcp`.

## 1. Build

```powershell
cargo build --release
```

Binary path:
- Windows: `target\release\twfwb.exe`
- Linux / macOS: `target/release/twfwb`

Verify standalone CLI benchmarks if needed:

```powershell
.\target\release\twfwb.exe --headless-bench
.\target\release\twfwb.exe --bench-1m --iters 5
```

## 2. MCP Server Registration

Register `twfwb` as a stdio MCP server in your AI client (Antigravity, Claude Desktop, Cursor, Codex, etc.):

```json
{
  "mcpServers": {
    "twfwb": {
      "command": "D:/a/tWFWB(thew World Festest Web Browser)이 되고싶은 웹 브라우저/target/release/twfwb.exe",
      "args": ["--mcp"]
    }
  }
}
```

Protocol details:
- Transport: `stdin`/`stdout` (supports both newline-delimited JSON-RPC 2.0 and `Content-Length` framing).
- Supported MCP methods: `initialize`, `notifications/initialized`, `ping`, `tools/list`, `tools/call`.
- Built-in HTTP LRU cache (`Cache-Control`, `ETag`/`If-None-Match`, `Last-Modified`/`If-Modified-Since`, `304`) and per-tab BFCache are active automatically across navigations.

## 3. Supported Tools

| Tool | Required Args | Optional Args | Description |
| :--- | :--- | :--- | :--- |
| `browser_navigate` | `url` (or `action`) | `action`: `"goto"` \| `"back"` \| `"forward"` \| `"reload"` | Navigate to a URL or move through tab history using HTTP cache & BFCache. |
| `browser_snapshot` | — | `max_nodes` (int, default `120`, max `500`) | Extract the current page's semantic outline (headings/landmarks/text) and interactive elements (`node_id`, `id`, `tag`, `role`, `text`, `href`, `input_type`, `value`, `selector`). |
| `browser_click` | `selector_or_id` | — | Click an element matched by `node:<id>`, `#id`, bare `id`, CSS selector, or interactive label; dispatches JS `click`, toggles controls, submits forms, or follows `<a href>`. |
| `browser_type` | `selector_or_id`, `text` | `clear` (bool, default `true`), `submit` (bool, default `false`) | Focus a text input/textarea, type `text`, dispatch `input`/`change` events, and optionally submit the enclosing form. |
| `browser_eval` | `js_code` | — | Evaluate ES6+ JavaScript (`class`, `Map`/`Set`, `async`/`await`, DOM APIs) in the active page context and return serialized result + console logs. |
| `browser_metrics` | — | — | Return DOM node count, layout boxes, display commands, per-stage timings (`html_parse_us`, `css_parse_us`, `style_us`, `layout_us`, `display_list_us`, `total_us`, `total_ms`), and HTTP cache stats. |

## 4. Security Boundaries

- External `http://` / `https://` pages cannot navigate to or click into `twfwb://`, `file://`, or direct `data:` URLs.
- `POST`, `Cache-Control: no-store`, and `Set-Cookie` responses are never stored in the HTTP cache; cached responses are isolated by `(canonical_url, cookie_fingerprint)`.
- JavaScript execution enforces hard VM step (`MAX_JS_STEPS = 100_000`) and call-depth (`64`) caps.

## 5. JSON-RPC Usage Example

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"agent","version":"1.0"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"browser_navigate","arguments":{"url":"twfwb://js-lab"}}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"browser_snapshot","arguments":{"max_nodes":80}}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"browser_type","arguments":{"selector_or_id":"#todo-input","text":"Ship MCP"}}}
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"browser_click","arguments":{"selector_or_id":"#todo-add"}}}
{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"browser_eval","arguments":{"js_code":"document.querySelectorAll('li').length"}}}
{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"browser_metrics","arguments":{}}}
```
