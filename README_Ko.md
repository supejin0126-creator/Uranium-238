<div align="center">

# Uranium-238

**Chromium, WebKit, V8 없이 순수 Rust로 처음부터 만든 웹 브라우저 엔진.** GPU 창으로 띄워 쓰거나, `--mcp`로 실행해 AI 에이전트가 직접 조작하게 할 수 있습니다.

[![Rust](https://img.shields.io/badge/Rust-Edition%202021-orange?logo=rust)](https://www.rust-lang.org/)
[![Unsafe](https://img.shields.io/badge/unsafe-src%2F%200건-brightgreen)](#엔지니어링-원칙)
[![MCP](https://img.shields.io/badge/MCP-JSON--RPC%202.0-purple)](./SKILL.md)
[![Tests](https://img.shields.io/badge/tests-220%20passed-brightgreen)](#개발-및-검증)

[English](./README.md) · **한국어** · [MCP 스킬 가이드 (`SKILL.md`)](./SKILL.md)

![Uranium-238이 CSS Grid, SVG, 폼 컨트롤 데모 페이지를 렌더링한 화면](docs/screenshot.png)

<sub>`uranium://lab`을 Linux에서 실행한 실제 화면</sub>

</div>


---

## 빠른 시작

```bash
git clone https://github.com/supejin0126-creator/Uranium-238.git
cd Uranium-238

# 릴리즈 바이너리 빌드
cargo build --release

# GUI 브라우저 실행 (기본 시작 페이지: uranium://welcome)
cargo run --release

# 실창(GUI) 실시간 JS+DOM+Float+WebFont 스트레스 벤치마크 바로 열기
cargo run --release -- uranium://js-bench

# 헤드리스 벤치마크 실행
cargo run --release -- --headless-bench
cargo run --release -- --bench-1m --iters 5
```

Rust가 필요합니다. Linux에서 빌드, 테스트, GUI 실행을 확인했습니다. 글꼴은 Windows 시스템 글꼴을 우선으로 찾습니다.

> Ubuntu에서 한글이 네모로 보이면 `NotoSansCJK-Regular.ttc`를 `/usr/share/fonts/truetype/noto/`에 복사하세요. 현재 코드는 `opentype/noto/` 경로를 찾지 않습니다. macOS 시스템 글꼴 경로는 아직 없습니다.

<details>
<summary>내장 <code>uranium://</code> 페이지 및 CLI 플래그 목록</summary>

| URL / 플래그 | 설명 |
| :--- | :--- |
| `uranium://welcome` | 시작 포털 및 스마트 옴니박스 검색 허브 |
| `uranium://js-bench` | 실창(GUI) 고부하 스트레스 벤치마크 (`class`/`Map`/`Set`, 다단 `async/await`, `querySelectorAll`, `float`, `@font-face`, `@keyframes`, 실시간 FPS·단계별 ms HUD) |
| `uranium://lab` | CSS Grid, `calc()`, SVG, 그라데이션, 그림자, 폼 컨트롤 랩 |
| `uranium://js-lab` | 동기 JS VM, DOM 이벤트, `localStorage`, Console REPL 랩 |
| `uranium://async-lab` | `Promise`, `async`/`await`, `fetch()`, `requestAnimationFrame` 랩 |
| `uranium://motion-lab` | CSS `transform`, `transition`, `@keyframes`, `position: sticky` 랩 |
| `uranium://bench`, `uranium://bench-100k`, `uranium://bench-1m` | 소형 · 10만 · 100만 노드 DOM 스트레스 벤치마크 |
| `uranium://bookmarks`, `uranium://history`, `uranium://downloads`, `uranium://storage` | 내장 브라우저 관리 페이지 |
| `uranium://arch`, `view-source:<url>` | 아키텍처 안내 및 소스 보기 |
| `--mcp` | `stdin`/`stdout` JSON-RPC 2.0 MCP 서버 실행 |
| `--headless-bench`, `--bench-100k`, `--bench-1m`, `--dump-layout [URL]` | 헤드리스 벤치마크 및 레이아웃 트리 덤프 |

</details>

---

## AI 에이전트에 연결하기 (MCP)

stdio MCP 클라이언트(Claude Desktop, Cursor, Antigravity 등)에 등록합니다.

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

도구는 `browser_navigate`, `browser_snapshot`, `browser_click`, `browser_type`, `browser_eval`, `browser_metrics` 6개입니다. 전체 스키마는 [SKILL.md](./SKILL.md)에 있습니다.

클라이언트 없이 터미널에서 바로 확인할 수도 있습니다. 아래 내용을 `session.jsonl`로 저장하세요. 할 일을 하나 입력하고 추가 버튼을 누른 뒤 항목 수를 셉니다.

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

처음 실행했을 때 마지막 응답에는 항목 수 `"3"`과 콘솔 로그 `added todo: Ship MCP`가 담깁니다.

---

## 주요 기능

- **순수 Rust 렌더링 엔진 (`src/engine/`)**
  - 아레나 DOM(`DomTree`), SWAR 바이트 스캔 및 `std::thread::scope` 병렬 `<body>` 청크 HTML5 파서, `O(#controls)` 폼 초기화.
  - CSS3 캐스케이드: `@media`(Level 4 범위 문법 `(width >= 768px)` 포함), `!important` 우선순위, `@layer`, `@supports`, `:is()`/`:where()`/`:not()`, `[attr^=|*=|$=|~=| |=]`, 중첩 `var(--name, fallback)`, 8바이트 인터닝 `calc()`/`min()`/`max()`/`clamp()`, `@font-face`, `transform`/`transition`/`@keyframes`, `position: sticky`.
  - FNV-1a 역인덱스, `Arc` COW `ComputedStyle`, 워커 로컬 스타일 공유 캐시 기반 멀티스레드 스타일 계산.
  - Block, Inline, `float`/`clear`(BFC), Flex, Grid(`repeat`, `minmax`, `auto`, `fr`), Table, SVG, Form 레이아웃과 뷰포트 컬링 디스플레이 리스트·지연 dirty-bit 증분 갱신.
- **커스텀 ES6+ JavaScript VM (`src/engine/js/`)**
  - `class`/`extends`, `Map`/`Set`, 디스트럭처링·스프레드, 클로저, `Promise`/`async`·`await`, 마이크로태스크/타이머/rAF 스케줄러, `fetch()`, DOM 및 이벤트 버블링, `localStorage`/`sessionStorage`, DevTools Console REPL.
  - 스텝·재귀 상한(`MAX_JS_STEPS = 100_000`, `MAX_JS_CALL_DEPTH = 64`)으로 무한 루프 차단.
- **GPU 데스크톱 셸 및 캐시 (`src/gpu/`, `src/font/`, `src/net/`, `src/shell/`, `src/storage/`)**
  - `wgpu` 인스턴스드 SDF + 이미지/텍스트 배치 렌더러, `fontdue` R8 글리프 아틀라스, TTF/OTF `@font-face` 동적 로드.
  - 멀티탭 UI, 스마트 옴니박스, 북마크 바, 방문 기록, 다운로드 관리자, 읽기 모드, 페이지 내 찾기, 줌, 세션 복구, F12 DevTools(`Elements`, `Network`, `Storage`, `Console`).
  - 스레드 안전 인메모리 HTTP LRU 캐시(`Cache-Control`, `ETag`/`If-None-Match`, `Last-Modified`/`If-Modified-Since`, `304`, 쿠키 핑거프린트 격리) 및 뒤로/앞으로 가기 즉시 복원용 탭별 BFCache.
- **헤드리스 `--mcp` AI 에이전트 서버 (`src/mcp/`, [SKILL.md](./SKILL.md))**
  - 외부 크레이트 없는 `stdin`/`stdout` JSON-RPC 2.0 서버(개행 구분 JSON 및 `Content-Length` 프레이밍 동시 지원).
  - 제공 툴 6종: `browser_navigate`, `browser_snapshot`, `browser_click`, `browser_type`, `browser_eval`, `browser_metrics`.

---

## 현재 한계

- v0.1.0 실험 단계 엔진입니다. 모든 실제 웹사이트가 제대로 보이지는 않을 수 있습니다.
- JavaScript는 자체 VM으로 실행하며, 실행 스텝 100,000회와 호출 깊이 64의 상한이 있습니다.

---

## 벤치마크

`cargo run --release` (`1280x800`) 실측 결과:

| 벤치마크 | DOM 노드 수 | 박스 / 디스플레이 커맨드 | 평균 엔진 시간 | 세부 내역 / 비고 |
| :--- | ---: | ---: | ---: | :--- |
| `uranium://arch` | `107` | `40` / `59` | **`141.9 us`** | `min 89 us` (50회 평균) |
| `uranium://welcome` | `210` | `71` / `161` | **`304.3 us`** | `min 207 us` (50회 평균) |
| `uranium://bench` | `610` | `200` / `395` | **`1.30 ms`** | `min 963 us` (50회 평균) |
| `uranium://bench-100k` | `100,071` | `46,909` / `89,125` | **`29.0 ms`** | `min 26.8 ms` (5회 평균) · 증분 Hover `7 us` |
| `uranium://bench-1m` (`--headless-bench`) | `1,000,359` | `468,919` / `890,944` | **`225.6 ms`** | HTML `92.9 ms` · Style `18.2 ms` · Layout `77.8 ms` · DL `22.3 ms` |
| `uranium://bench-1m` (`--bench-1m --iters 5`) | `1,000,359` | `468,919` / `890,944` | **`247.2 ms`** | `min 235.8 ms` · VP 컬링 `320 cmds (230 us)` · 증분 Hover `10 us` |

측정한 컴퓨터 사양은 `TODO: CPU / GPU / OS`입니다. 성능은 하드웨어에 따라 크게 달라집니다. 2코어 Linux 클라우드 VM에서는 `--bench-1m --iters 5` 평균이 약 596 ms였습니다. 다른 브라우저 엔진과 비교한 수치는 아닙니다.

---

## 아키텍처

```mermaid
flowchart LR
    Net["NetWorkerPool<br/>HTTP LRU 캐시 · 쿠키 · SVG"] --> HTML["병렬 HTML5 파서<br/>SWAR · 아레나 DomTree"]
    HTML --> CSS["CSS3 & 스타일<br/>@media L4 · !important · CalcId · FNV 캐시"]
    HTML --> JS["커스텀 ES6+ JS VM<br/>class · Map/Set · async/await · fetch"]
    JS <--> HTML
    CSS --> Layout["병렬 레이아웃<br/>Block · Inline · Float · Flex · Grid · SVG"]
    Layout --> DL["뷰포트 컬링 DisplayList<br/>MotionRuntime · DirtyTracker"]
    DL --> GPU["wgpu GPU 셸<br/>SDF 배치 · fontdue 아틀라스 · BFCache · DevTools"]
    Layout --> MCP["--mcp JSON-RPC 2.0 서버<br/>navigate · snapshot · click · type · eval · metrics"]
```

---

## 프로젝트 구조

```text
src/
├── engine/    # HTML5, CSS3, Style, Layout, DisplayList, Motion, ES6+ JS VM
├── font/      # fontdue R8 아틀라스, 스레드 안전 TextMeasurer, @font-face 로더
├── gpu/       # wgpu 인스턴스드 SDF & 텍스트/이미지 배치 렌더러 + WGSL 셰이더
├── mcp/       # 무의존성 JSON-RPC 2.0 stdio MCP 서버 및 에이전트 툴
├── net/       # 멀티스레드 네트워크 풀, HTTP LRU 캐시, SVG 래스터라이저, 내장 페이지
├── shell/     # 멀티탭 UI, BFCache, 내비게이션, 입력 처리, F12 DevTools
├── storage/   # 영속 북마크, 방문 기록, RFC 6265 쿠키, WebStorage, 탭 세션
├── cli.rs     # 헤드리스 벤치마크 및 레이아웃 덤프 러너
└── main.rs    # GUI 및 CLI 진입점
```

---

## 엔지니어링 원칙

- **`src/` 내 `unsafe` 0건** — 엔진·GPU 래퍼·JS VM·MCP 서버 전체를 안전한 Rust로 작성.
- **직접 의존성 크레이트 9개 유지** — `winit`, `wgpu`, `pollster`, `bytemuck`, `fontdue`, `ureq`, `image`, `arboard`, `encoding_rs` (병렬 처리는 `std::thread::scope`만 사용).
- **모듈 크기 상한** — 모든 `.rs` 및 `.wgsl` 파일 `<= 650`줄 유지.
- **보안 경계** — `http(s)://` 페이지의 `uranium://`·`file://`·직접 `data:` 이동/로드 차단, `POST`·`Cache-Control: no-store`·`Set-Cookie` 응답 미캐싱, `(canonical_url, cookie_fingerprint)` 기반 캐시 키 격리.

---

## 개발 및 검증

```bash
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

최신 검증 기준선: `clippy` 경고 `0`건 · **`220 passed, 0 failed, 0 ignored`** (`118`개 유닛 + `20`개 스위트 `102`개 통합 테스트).

---

## 라이선스

[GNU General Public License v3.0](LICENSE) 라이선스를 따릅니다.

---

AI 에이전트가 쓸 수 있는 작은 브라우저 엔진이 흥미롭다면, 스타 하나가 다른 사람들이 발견하는 데 도움이 됩니다.
