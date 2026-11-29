use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use encoding_rs::EUC_KR;
use uranium_238::engine::DisplayCommand;
use uranium_238::font::FontAtlas;
use uranium_238::gpu::{BatchBuffer, ViewportMetrics};
use uranium_238::shell::{BrowserShell, KeyAction};
use uranium_238::storage::BrowserStorage;

#[test]
fn real_world_korean_euc_kr_portal_ellipsis_opacity_rounded_clip_and_redirect_cookie() {
    let html_unicode = r#"<!DOCTYPE html>
<html>
<head>
  <meta charset="euc-kr">
  <title>한국 뉴스 포털</title>
  <style>
    body { margin: 0; padding: 16px; background: #0b1120; color: #f8fafc; font-size: 14px; }
    .hero-card {
      width: 240px;
      height: 90px;
      border-radius: 16px;
      overflow: hidden;
      background-color: #1e293b;
      padding: 10px;
    }
    .headline {
      width: 120px;
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
    }
    .dim-overlay {
      margin-top: 12px;
      padding: 10px;
      background-color: #2563eb;
      opacity: 0.5;
    }
  </style>
</head>
<body>
  <div class="hero-card">
    <div class="headline">속보: 차세대 브라우저 렌더링 엔진 성능이 크게 향상되었습니다</div>
  </div>
  <div class="dim-overlay"><span>반투명 오버레이 텍스트</span></div>
</body>
</html>"#;
    let (euc_kr_body, _, _) = EUC_KR.encode(html_unicode);

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test HTTP portal server");
    let addr = listener.local_addr().unwrap();
    let srv = thread::spawn(move || {
        for req_i in 0..2 {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            if req_i == 0 {
                let resp = "HTTP/1.1 302 Found\r\nLocation: /kr-news\r\nSet-Cookie: kr_gate=1; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = s.write_all(resp.as_bytes());
            } else {
                let has_hop_cookie = req
                    .lines()
                    .any(|l| l.to_ascii_lowercase().starts_with("cookie:") && l.contains("kr_gate=1"));
                assert!(has_hop_cookie, "hop 1 must send hop-0 Set-Cookie");
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    euc_kr_body.len()
                );
                let _ = s.write_all(hdr.as_bytes());
                let _ = s.write_all(&euc_kr_body);
            }
        }
    });

    let shell = BrowserShell::with_storage(
        &format!("http://{addr}/entry"),
        1280.0,
        800.0,
        BrowserStorage::in_memory(),
    );
    assert_eq!(shell.active().title, "한국 뉴스 포털");
    assert_eq!(shell.storage.cookie_snapshot().len(), 1);
    assert_eq!(shell.storage.cookie_snapshot()[0].name, "kr_gate");

    let page_cmds = shell.active().doc.display_list();
    assert!(
        page_cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::PushRoundedClip { border_radius, .. } if *border_radius > 10.0)),
        "rounded clip expected for .hero-card"
    );
    assert!(
        page_cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::PushOpacity { opacity } if (*opacity - 0.5).abs() < 0.05)),
        "PushOpacity expected for .dim-overlay"
    );
    assert!(
        page_cmds.iter().any(|c| matches!(c, DisplayCommand::Text { text, .. } if text.ends_with("..."))),
        "text-overflow: ellipsis truncation expected"
    );

    let frame = shell.build_frame_commands();
    let mut atlas = FontAtlas::new();
    let mut batcher = BatchBuffer::new();
    batcher.build(
        &frame,
        &mut atlas,
        ViewportMetrics {
            logical_w: 1280.0,
            logical_h: 800.0,
            phys_w: 1280,
            phys_h: 800,
            scale_factor: 1.0,
        },
    );
    assert!(
        batcher.instances.iter().any(|inst| inst.clip_params[1] > 0.5),
        "BatchBuffer must preserve rounded clip params in shader instances"
    );
    srv.join().unwrap();
}

#[test]
fn real_world_docs_and_wikipedia_semantic_layout_fixed_devtools_pre_and_italic() {
    let docs_html = r##"<!DOCTYPE html>
<html>
<head>
  <title>Wiki &amp; Docs Integration Fixture</title>
  <style>
    body { margin: 0; font-size: 14px; background: #0f172a; color: #e2e8f0; }
    header.fixed-top { position: fixed; top: 0; left: 0; width: 100%; height: 48px; background: #1e293b; }
    .layout { display: grid; grid-template-columns: 240px 1fr; gap: 16px; padding: 64px 20px 20px 20px; }
    pre.code { white-space: pre; padding: 10px; background: #020617; }
    .ital { font-style: italic; }
  </style>
</head>
<body>
  <header id="top-nav" class="fixed-top"><strong>Rust/MDN Docs</strong> · <em>Ref</em></header>
  <main class="layout">
    <aside class="infobox">
      <dl><dt>Engine</dt><dd>Arena + CSS3</dd></dl>
      <hr/>
      <table><thead><tr><th>Stage</th><th>Target</th></tr></thead><tbody><tr><td>Style</td><td>O(N)</td></tr></tbody></table>
    </aside>
    <article>
      <blockquote class="ital">Quoted semantic passage</blockquote>
      <pre class="code">fn main() {
    println!("line2");
}</pre>
      <figure>
        <svg width="40" height="24" viewBox="0 0 40 24"><rect x="2" y="2" width="36" height="20" fill="#38bdf8"/></svg>
        <figcaption>Figure 1</figcaption>
      </figure>
      <div style="height: 1600px;">Long scroll body</div>
    </article>
  </main>
</body>
</html>"##;

    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    shell.active_mut().doc = uranium_238::engine::PageDocument::render_page(docs_html, "", 1280.0, 698.0);
    shell.handle_key_action(KeyAction::ToggleDevTools);

    let nav_id = shell
        .active()
        .doc
        .inspect_dom_tree()
        .into_iter()
        .find(|n| n.label.contains("#top-nav"))
        .expect("#top-nav must exist")
        .node_id;
    assert!(shell.active().doc.is_node_fixed(nav_id));

    let ital_id = shell
        .active()
        .doc
        .inspect_dom_tree()
        .into_iter()
        .find(|n| n.label.contains("blockquote"))
        .expect("blockquote must exist")
        .node_id;
    let ital_info = shell.active().doc.inspect_node(ital_id).unwrap();
    assert!(ital_info
        .computed_styles
        .iter()
        .any(|(k, v)| k == "font-style" && v == "italic"));

    // Select fixed header in DevTools and scroll down: highlight rect y must remain pinned near top!
    shell.open_devtools_on_node(Some(nav_id));
    shell.handle_scroll(-400.0);
    assert!(shell.active().scroll_y > 100.0);

    let find_border_y = |cmds: &[DisplayCommand]| {
        cmds.iter().rev().find_map(|c| match c {
            DisplayCommand::Border { rect, width, .. } if (*width - 1.5).abs() < 0.01 => Some(rect.y),
            _ => None,
        })
    };
    let y_scrolled = find_border_y(&shell.build_frame_commands()).expect("highlight border drawn");
    assert!(
        (y_scrolled - uranium_238::shell::CHROME_TOP_HEIGHT).abs() < 4.0,
        "fixed node highlight y={y_scrolled} must stay pinned at CHROME_TOP_HEIGHT despite scroll_y"
    );

    // Preformatted block should keep multiple Text lines preserving line2 indentation.
    let pre_texts: Vec<&str> = shell
        .active()
        .doc
        .display_list()
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::Text { text, .. } if text.contains("println") || text.contains("fn main") => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(pre_texts.len() >= 2, "pre block must emit separate preserved lines: {pre_texts:?}");
}
