use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use uranium_238::engine::DisplayCommand;
use uranium_238::font::FontAtlas;
use uranium_238::gpu::{BatchBuffer, ViewportMetrics};
use uranium_238::net::{
    decode_image_rgba, execute_js_fetch, fetch_bytes, fetch_image_for_page, fetch_url,
    is_link_navigation_allowed, is_subresource_allowed, normalize_url, resolve_url,
    validated_base_href,
};
use uranium_238::shell::{BrowserShell, CHROME_TOP_HEIGHT};
use uranium_238::storage::BrowserStorage;

struct RecordedRequest {
    path: String,
    headers_lower: String,
}

fn spawn_mock_http_server<F>(expected_reqs: usize, responder: F) -> (String, mpsc::Receiver<RecordedRequest>, thread::JoinHandle<()>)
where
    F: Fn(&str, &str) -> (u16, &'static str, Vec<u8>) + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock external HTTP server");
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        for _ in 0..expected_reqs {
            let (mut stream, _) = listener.accept().expect("accept HTTP client");
            let (path, headers_lower) = read_http_req(&mut stream);
            let _ = tx.send(RecordedRequest {
                path: path.clone(),
                headers_lower: headers_lower.clone(),
            });
            let (status, content_type, body) = responder(&path, &headers_lower);
            let reason = match status {
                200 => "OK",
                403 => "Forbidden",
                404 => "Not Found",
                _ => "Error",
            };
            let head = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    (base_url, rx, handle)
}

fn read_http_req(stream: &mut TcpStream) -> (String, String) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut raw = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                raw.extend_from_slice(&chunk[..n]);
                if raw.windows(4).any(|w| w == b"\r\n\r\n") || raw.len() > 16384 {
                    break;
                }
            }
        }
    }
    let text = String::from_utf8_lossy(&raw);
    let first_line = text.lines().next().unwrap_or("");
    let path = first_line.split_whitespace().nth(1).unwrap_or("/").to_string();
    (path, text.to_ascii_lowercase())
}

fn sync_shell(start_url: &str) -> BrowserShell {
    BrowserShell::with_storage(start_url, 1280.0, 800.0, BrowserStorage::in_memory())
}

#[test]
fn omnibox_external_routing_and_cross_scheme_isolation() {
    assert_eq!(normalize_url("localhost:3000/docs"), "http://localhost:3000/docs");
    assert_eq!(normalize_url("127.0.0.1:8080/api"), "http://127.0.0.1:8080/api");
    assert_eq!(normalize_url("[::1]:9000"), "http://[::1]:9000");
    assert_eq!(normalize_url("10.0.0.2:8000"), "http://10.0.0.2:8000");
    assert_eq!(normalize_url("doc.rust-lang.org/book"), "https://doc.rust-lang.org/book");
    assert_eq!(
        normalize_url("rust browser engine"),
        "https://html.duckduckgo.com/html/?q=rust+browser+engine"
    );

    // HTTP pages cannot escape to local files, internal schemes, or navigate directly to data: URIs.
    assert!(!is_link_navigation_allowed("https://news.ycombinator.com/", "file:///C:/Windows/win.ini"));
    assert!(!is_link_navigation_allowed("https://news.ycombinator.com/", "uranium://welcome"));
    assert!(!is_link_navigation_allowed("https://news.ycombinator.com/", "data:text/html,<h1>x</h1>"));
    assert!(is_link_navigation_allowed("https://news.ycombinator.com/", "https://example.org/next"));

    // Only safe raster/SVG subresource data: MIME types are permitted.
    assert!(is_subresource_allowed("https://example.org/", "data:image/png;base64,AAAA"));
    assert!(is_subresource_allowed("https://example.org/", "data:image/svg+xml,<svg/>"));
    assert!(is_subresource_allowed("https://example.org/", "data:application/javascript,1"));
    assert!(!is_subresource_allowed("https://example.org/", "data:text/html,<script/>"));
    assert!(!is_subresource_allowed(
        "https://example.org/",
        "data:application/octet-stream,AAAA"
    ));
    assert!(!is_link_navigation_allowed(
        "https://example.org/",
        "data:application/javascript,1"
    ));

    // Standard URL resolution preserves root-relative and protocol-relative targets.
    assert_eq!(
        resolve_url("https://sub.example.com/a/b.html", "//cdn.example.com/app.css"),
        "https://cdn.example.com/app.css"
    );
    assert_eq!(
        resolve_url("https://sub.example.com/a/b.html", "/static/logo.svg"),
        "https://sub.example.com/static/logo.svg"
    );
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((triple >> 6) & 0x3F) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(triple & 0x3F) as usize] as char } else { '=' });
    }
    out
}

fn make_solid_png_data_uri(r: u8, g: u8, b: u8, a: u8) -> String {
    use image::{ColorType, ImageEncoder};
    let mut png = Vec::new();
    let enc = image::codecs::png::PngEncoder::new(&mut png);
    enc.write_image(&[r, g, b, a], 1, 1, ColorType::Rgba8.into())
        .expect("encode 1x1 PNG");
    format!("data:image/png;base64,{}", encode_base64(&png))
}

#[test]
fn data_uri_svg_and_raster_images_decode_and_queue_in_shell() {
    // 1x1 red PNG via base64 data URI
    let red_png_b64 = make_solid_png_data_uri(255, 0, 0, 255);
    let fetched_png = fetch_bytes(&red_png_b64).expect("base64 data PNG must decode");
    let dec_png = decode_image_rgba(&fetched_png.bytes).expect("PNG decoder must decode data URI bytes");
    assert_eq!((dec_png.width, dec_png.height), (1, 1));
    assert_eq!(dec_png.rgba, vec![255, 0, 0, 255]);

    // SVG data URI + external HTTP .svg image rendered inside a page through BrowserShell
    let data_svg = "data:image/svg+xml;utf8,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20width%3D%2224%22%20height%3D%2224%22%20viewBox%3D%220%200%2024%2024%22%3E%3Crect%20x%3D%222%22%20y%3D%222%22%20width%3D%2220%22%20height%3D%2220%22%20fill%3D%22%232563eb%22%2F%3E%3C%2Fsvg%3E";
    let fetched_svg = fetch_bytes(data_svg).expect("UTF-8 data SVG must decode");
    let dec_svg = decode_image_rgba(&fetched_svg.bytes).expect("SVG rasterizer must decode data SVG");
    assert_eq!((dec_svg.width, dec_svg.height), (24, 24));
    assert!(dec_svg
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[2] > 200 && px[3] > 200));

    let page_png = red_png_b64.clone();
    let (base, _rx, srv) = spawn_mock_http_server(2, move |path, _| match path {
        "/page" => {
            let html = format!(
                r#"<!doctype html><html><head><title>Images</title></head><body>
                <img src="{data_svg}" width="24" height="24" alt="inline">
                <img src="{page_png}" width="16" height="16" alt="png">
                <img src="/logo.svg" width="32" height="32" alt="extsvg">
                </body></html>"#
            );
            (200, "text/html; charset=utf-8", html.into_bytes())
        }
        "/logo.svg" => {
            let svg = r##"<svg width="32" height="32" viewBox="0 0 32 32"><circle cx="16" cy="16" r="10" fill="#10b981"/></svg>"##;
            (200, "image/svg+xml", svg.as_bytes().to_vec())
        }
        _ => (404, "text/plain", b"not found".to_vec()),
    });

    let page_url = format!("{base}/page");
    let (ext_url, dec_ext, _log) = fetch_image_for_page(&page_url, "/logo.svg").expect("HTTP SVG image fetch");
    assert!(ext_url.ends_with("/logo.svg"));
    assert_eq!((dec_ext.width, dec_ext.height), (32, 32));
    assert!(dec_ext
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[1] > 150 && px[3] > 200));

    let upper_data_png = red_png_b64.replacen("data:", "DATA:", 1);
    assert!(is_subresource_allowed(&page_url, &upper_data_png));
    let upper_dec = fetch_bytes(&upper_data_png).expect("uppercase DATA: image scheme must decode");
    assert_eq!(decode_image_rgba(&upper_dec.bytes).expect("decode").rgba, vec![255, 0, 0, 255]);

    let mut shell = sync_shell("uranium://welcome");
    shell.navigate(&page_url);
    let queued = shell.take_pending_gpu_images();
    assert!(
        queued.len() >= 2,
        "data: PNG and SVG images should decode into pending GPU texture uploads, got {}",
        queued.len()
    );

    let frame = shell.build_frame_commands();
    let mut batcher = BatchBuffer::new();
    let mut atlas = FontAtlas::new();
    let mut slots = std::collections::HashMap::new();
    for (idx, q) in queued.iter().enumerate() {
        slots.insert(q.0.clone(), idx);
    }
    let vm = ViewportMetrics {
        logical_w: 1280.0,
        logical_h: 800.0,
        phys_w: 1280,
        phys_h: 800,
        scale_factor: 1.0,
    };
    batcher.build_with_images(&frame, &mut atlas, vm, Some(&slots));
    assert!(!batcher.instances.is_empty(), "GPU BatchBuffer should accept SVG/data image frames");
    let _ = srv.join();
}

#[test]
fn mock_http_renders_4xx_html_sends_browser_headers_and_filters_referer() {
    let (base, rx, srv) = spawn_mock_http_server(3, |path, _| match path {
        "/missing" => (
            404,
            "text/html; charset=utf-8",
            b"<html><head><title>Custom 404</title></head><body><h1>Page Missing From Site</h1></body></html>".to_vec(),
        ),
        "/subresource-404.png" => (404, "text/plain", b"nope".to_vec()),
        "/api/check" => (200, "application/json", br#"{"ok":true}"#.to_vec()),
        _ => (200, "text/html", b"ok".to_vec()),
    });

    // 1. Document navigation returns the HTTP 404 server HTML page with status=404 instead of failing.
    let mut shell = sync_shell("uranium://welcome");
    let missing_url = format!("{base}/missing");
    shell.navigate(&missing_url);
    assert_eq!(shell.active().url, missing_url);
    let rendered_404 = shell.active().doc.display_list().iter().any(|c| {
        matches!(c, DisplayCommand::Text { text, .. } if text.contains("Page Missing From Site"))
    });
    assert!(rendered_404, "HTTP 404 server HTML must be rendered in document viewport");

    // 2. Subresource fetches still reject HTTP >= 400.
    let sub_err = fetch_bytes(&format!("{base}/subresource-404.png"));
    assert!(sub_err.is_err(), "subresource HTTP 404 must error");

    // 3. HTTP->HTTP JS fetch sends browser headers + fragment-stripped Referer.
    let req = uranium_238::engine::JsFetchRequest {
        request_id: 9,
        url: format!("{base}/api/check"),
        method: "GET".to_string(),
        headers: Vec::new(),
        body: None,
    };
    let (resp, _log) = execute_js_fetch(
        shell.active().id,
        &format!("{base}/missing#secret-fragment"),
        &req,
        None,
    );
    assert!(resp.ok);

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut recorded = Vec::new();
    while recorded.len() < 3 && Instant::now() < deadline {
        if let Ok(r) = rx.recv_timeout(Duration::from_millis(500)) {
            recorded.push(r);
        }
    }
    assert_eq!(recorded.len(), 3);
    assert_eq!(recorded[0].path, "/missing");
    assert_eq!(recorded[1].path, "/subresource-404.png");
    assert_eq!(recorded[2].path, "/api/check");
    // Request 0 came from uranium://welcome -> http://..., so Referer must NOT leak internal scheme.
    assert!(recorded[0].headers_lower.contains("mozilla/5.0"));
    assert!(recorded[0].headers_lower.contains("accept-language: ko-kr"));
    assert!(!recorded[0].headers_lower.contains("uranium://"));

    // Request 2 came from http://.../missing#secret-fragment -> http://..., keeping Referer without fragment.
    assert!(recorded[2].headers_lower.contains("referer: http://127.0.0.1:"));
    assert!(!recorded[2].headers_lower.contains("secret-fragment"));
    let _ = srv.join();
}

#[test]
fn portal_welcome_and_search_include_external_web_links_and_forms() {
    let welcome = fetch_url("uranium://welcome").expect("uranium://welcome should fetch");
    assert!(welcome.html.contains("uranium://search"));
    assert!(welcome.html.contains("https://html.duckduckgo.com/html/"));
    assert!(welcome.html.contains("https://example.com"));

    let search = fetch_url("uranium://search?q=example").expect("uranium://search should fetch");
    assert!(search.html.contains("https://html.duckduckgo.com/html/?q=example"));
    assert!(search.html.contains("https://example.com"));
}

#[test]
fn base_href_recursive_css_import_srcset_and_window_location_work_e2e() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    // Security guard: http(s) <base href> must never escalate to file:// or uranium://
    assert!(validated_base_href(
        "https://example.com/a/b",
        r#"<html><head><base href="file:///C:/Windows/"></head></html>"#
    )
    .is_none());
    assert_eq!(
        validated_base_href(
            "https://example.com/a/b",
            r#"<html><head><base href="/cdn/v2/"></head></html>"#
        )
        .as_deref(),
        Some("https://example.com/cdn/v2/")
    );

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind wave2 mock server");
    listener
        .set_nonblocking(true)
        .expect("set mock server nonblocking");
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);

    let srv = thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let (path, _) = read_http_req(&mut stream);
                    let svg_hero = br##"<svg width="20" height="20" viewBox="0 0 20 20"><rect x="0" y="0" width="20" height="20" fill="#2563eb"/></svg>"##;
                    let svg_lazy = br##"<svg width="16" height="16" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6" fill="#10b981"/></svg>"##;
                    let (status, ct, body): (u16, &str, &[u8]) = match path.as_str() {
                        "/app/index.html?mode=live" => (
                            200,
                            "text/html; charset=utf-8",
                            br#"<!doctype html>
<html>
<head>
  <title>RealWeb</title>
  <base href="/cdn/v2/">
  <link rel="stylesheet" href="entry.css">
</head>
<body>
  <div id="css_probe" class="card">CSS</div>
  <div id="loc_inline"></div>
  <div id="loc_ext"></div>
  <picture><source srcset="hero.svg 1x, hero2x.svg 2x"><img alt="hero"></picture>
  <img data-src="lazy.svg" alt="lazy">
  <a href="details.html">NextLink</a>
  <script>document.getElementById("loc_inline").textContent = "SEARCH:" + window.location.search;</script>
  <script src="app.js"></script>
</body>
</html>"#,
                        ),
                        "/cdn/v2/entry.css" => (
                            200,
                            "text/css",
                            b"@import \"tokens.css\"; @import \"cycle.css\"; .card { padding: 14px; }",
                        ),
                        "/cdn/v2/tokens.css" => (
                            200,
                            "text/css",
                            b".card { color: rgb(34, 197, 94); font-size: 19px; }",
                        ),
                        "/cdn/v2/cycle.css" => (200, "text/css", b"@import \"entry.css\";"),
                        "/cdn/v2/app.js" => (
                            200,
                            "application/javascript",
                            b"var u = new URL('sub', window.location.href); document.getElementById('loc_ext').textContent = 'PATH:' + window.location.pathname + '|REL:' + u.pathname;",
                        ),
                        "/cdn/v2/hero.svg" => (200, "image/svg+xml", svg_hero),
                        "/cdn/v2/lazy.svg" => (200, "image/svg+xml", svg_lazy),
                        "/cdn/v2/details.html" => (
                            200,
                            "text/html",
                            b"<html><head><title>Details</title></head><body><h1>Base Link Target</h1></body></html>",
                        ),
                        _ => (404, "text/plain", b"not found"),
                    };
                    let head = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(body);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(8));
                }
                Err(_) => break,
            }
        }
    });

    // Enable async worker pool so external <picture><source srcset> and <img data-src> SVG images decode onto GPU queue.
    let mut shell = BrowserShell::with_storage(
        "uranium://welcome",
        1280.0,
        800.0,
        BrowserStorage::in_memory(),
    );
    shell.enable_async_network(None);
    shell.navigate_or_async(&format!("{base_url}/app/index.html?mode=live"));

    let mut uploaded = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        shell.poll_network();
        uploaded.extend(shell.take_pending_gpu_images());
        if shell.active().url.ends_with("/app/index.html?mode=live")
            && !shell.active().is_loading
            && uploaded.iter().any(|(k, _)| k.ends_with("/cdn/v2/hero.svg"))
            && uploaded.iter().any(|(k, _)| k.ends_with("/cdn/v2/lazy.svg"))
        {
            break;
        }
        thread::sleep(Duration::from_millis(12));
    }

    assert_eq!(
        shell.active().effective_base_url(),
        format!("{base_url}/cdn/v2/")
    );
    assert!(
        uploaded.iter().any(|(k, d)| k.ends_with("/cdn/v2/hero.svg") && (d.width, d.height) == (20, 20)),
        "picture/source srcset resolved via <base href> must upload SVG texture"
    );
    assert!(
        uploaded.iter().any(|(k, d)| k.ends_with("/cdn/v2/lazy.svg") && (d.width, d.height) == (16, 16)),
        "data-src resolved via <base href> must upload SVG texture"
    );

    let dl = shell.active().doc.display_list();
    assert!(dl.iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, .. } if text.contains("SEARCH:?mode=live")
    )));
    assert!(dl.iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, .. } if text.contains("PATH:/app/index.html|REL:/app/sub")
    )));
    // Verified tokens.css imported from entry.css styled .card text in green (#22c55e => r=34,g=197,b=94)
    assert!(dl.iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, color, .. }
            if text == "CSS" && color.r == 34 && color.g == 197 && color.b == 94
    )));

    // Clicking <a href="details.html"> must resolve relative to <base href="/cdn/v2/">
    let link_rect = dl
        .iter()
        .find_map(|c| match c {
            DisplayCommand::Text { rect, text, .. } if text == "NextLink" => Some(*rect),
            _ => None,
        })
        .expect("NextLink must render");
    shell.handle_click(link_rect.x + 8.0, CHROME_TOP_HEIGHT + link_rect.y + 6.0);
    let nav_deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < nav_deadline {
        shell.poll_network();
        if shell.active().url.ends_with("/cdn/v2/details.html") && !shell.active().is_loading {
            break;
        }
        thread::sleep(Duration::from_millis(12));
    }
    assert_eq!(shell.active().url, format!("{base_url}/cdn/v2/details.html"));

    stop.store(true, Ordering::Relaxed);
    let _ = srv.join();
}
