use std::fs;
use std::thread;
use std::time::Duration;

use super::*;

#[test]
fn builtin_pages_load_with_metrics() {
    for url in [
        "uranium://welcome",
        "uranium://bench",
        "uranium://arch",
        "uranium://lab",
        "uranium://async-lab",
        "uranium://motion-lab",
        "uranium://search?q=bench",
    ] {
        let res = fetch_url(url).expect("built-in page must load");
        assert_eq!(res.status, 200);
        assert!(res.bytes > 200);
        assert!(res.html.contains("<!DOCTYPE html>"));
    }
    let lab = fetch_url("uranium://lab").expect("uranium://lab must load");
    assert!(lab.html.contains("repeat(3, 1fr)"));
    assert!(lab.html.contains("calc("));
    assert!(lab.html.contains("linear-gradient("));
    assert!(lab.html.contains("box-shadow:"));
    assert!(lab.html.contains("<svg"));
    assert!(lab.html.contains("overflow: auto"));
    assert!(lab.html.contains("type=\"checkbox\""));
    assert!(lab.html.contains("type=\"radio\""));
    assert!(lab.html.contains("<select"));

    let search = fetch_url("uranium://search?q=lab&grid=on&mode=ultra&xss=%3Cscript%3E")
        .expect("search with form params should load");
    assert!(search.html.contains("grid=on"));
    assert!(search.html.contains("mode=ultra"));
    assert!(search.html.contains("&lt;script&gt;"));
    assert!(!search.html.contains("xss=<script>"));
}

#[test]
fn embedded_logo_png_fetches_and_decodes() {
    let res = fetch_bytes("uranium://logo.png").expect("logo.png should fetch");
    assert_eq!(res.content_type, "image/png");
    let img = decode_image_rgba(&res.bytes).expect("logo.png should decode");
    assert_eq!((img.width, img.height), (64, 64));
    assert_eq!(img.rgba.len(), 64 * 64 * 4);
}

#[test]
fn decode_image_rejects_oversized_or_corrupt_payloads() {
    assert!(matches!(decode_image_rgba(&[]), Err(NetError::Decode(_))));
    assert!(matches!(
        decode_image_rgba(b"not-an-image"),
        Err(NetError::Decode(_))
    ));
}

#[test]
fn normalize_and_resolve_urls() {
    assert_eq!(normalize_url(""), "uranium://welcome");
    assert_eq!(normalize_url("example.com"), "https://example.com");
    assert_eq!(normalize_url("HTTP://Example.COM/a"), "http://Example.COM/a");
    assert_eq!(normalize_url("C:\\temp\\a.html"), "file:///C:/temp/a.html");
    assert_eq!(
        resolve_url("https://example.com/docs/index.html", "guide.html"),
        "https://example.com/docs/guide.html"
    );
    assert_eq!(
        resolve_url(
            "https://example.com/docs/v1/index.html",
            "../v2/./guide.html?lang=ko"
        ),
        "https://example.com/docs/v2/guide.html?lang=ko"
    );
    assert_eq!(
        resolve_url("https://example.com/search?q=old#top", "?q=new"),
        "https://example.com/search?q=new"
    );
    assert_eq!(
        resolve_url("https://example.com/docs/index.html", "/about"),
        "https://example.com/about"
    );
    assert_eq!(
        resolve_url("uranium://welcome", "uranium://bench"),
        "uranium://bench"
    );
}

#[test]
fn form_get_url_encodes_params() {
    let url = build_form_get_url(
        "uranium://welcome",
        "uranium://search",
        &[("q".to_string(), "한글 test&1".to_string())],
    );
    assert_eq!(url, "uranium://search?q=%ED%95%9C%EA%B8%80+test%261");
}

#[test]
fn fetch_error_paths_and_error_page_escaping() {
    let missing_builtin = fetch_url("uranium://does-not-exist");
    assert!(matches!(missing_builtin, Err(NetError::NotFound(_))));

    let missing_file = fetch_url("file:///C:/__uranium_nonexistent_test_file_99999__.html");
    assert!(matches!(missing_file, Err(NetError::NotFound(_))));

    let err_html = render_error_page("https://bad.example/<script>", "err & \"quote\"");
    assert!(err_html.contains("&lt;script&gt;"));
    assert!(err_html.contains("err &amp; &quot;quote&quot;"));
}

#[test]
fn file_scheme_reads_local_file_and_strips_fragment_query() {
    let mut path = std::env::temp_dir();
    path.push("uranium_net_test_sample.html");
    fs::write(&path, "<html><title>Test</title><body>안녕</body></html>").unwrap();
    let url = format!(
        "file:///{}?v=1#section",
        path.display().to_string().replace('\\', "/")
    );
    let res = fetch_url(&url).expect("file:// should read temp file");
    assert!(res.html.contains("안녕"));
    let _ = fs::remove_file(&path);
}

#[test]
fn cross_scheme_link_and_subresource_policy() {
    assert!(!is_link_navigation_allowed(
        "https://example.com/page.html",
        "file:///C:/Windows/win.ini"
    ));
    assert!(!is_link_navigation_allowed(
        "http://example.com",
        "uranium://bench"
    ));
    assert!(!is_subresource_allowed(
        "https://example.com/page.html",
        "file:///C:/secret.css"
    ));
    assert!(!is_subresource_allowed(
        "http://example.com/page.html",
        "uranium://logo.png"
    ));
    assert!(is_subresource_allowed(
        "uranium://welcome",
        "uranium://logo.png"
    ));
    assert!(is_link_navigation_allowed(
        "https://example.com",
        "https://example.org/about"
    ));
}

#[test]
fn post_form_blocks_non_http_schemes_and_encodes_body() {
    assert_eq!(
        encode_form_urlencoded(&[
            ("user".to_string(), "a b".to_string()),
            ("pw".to_string(), "1&2".to_string()),
        ]),
        "user=a+b&pw=1%262"
    );
    let err = post_form_url("uranium://search", &[("q".to_string(), "secret".to_string())]);
    assert!(matches!(err, Err(NetError::Blocked(_))));
    let err_file = post_form_url(
        "file:///C:/test.html",
        &[("q".to_string(), "secret".to_string())],
    );
    assert!(matches!(err_file, Err(NetError::Blocked(_))));
}

#[test]
fn net_worker_pool_loads_page_and_image_nonblocking() {
    let pool = NetWorkerPool::new(2, None);
    pool.submit_page_load(1, 1, "uranium://welcome".to_string(), true);
    pool.submit_image_load(
        1,
        1,
        "uranium://welcome".to_string(),
        "uranium://logo.png".to_string(),
        "uranium://logo.png".to_string(),
    );

    let mut got_page = false;
    let mut got_img = false;
    let mut log_count = 0usize;
    for _ in 0..100 {
        for ev in pool.poll_events() {
            match ev {
                NetEvent::PageLoaded {
                    final_url, status, ..
                } => {
                    assert_eq!(final_url, "uranium://welcome");
                    assert_eq!(status, 200);
                    got_page = true;
                }
                NetEvent::ImageLoaded { src, result, .. } => {
                    assert_eq!(src, "uranium://logo.png");
                    let img = result.expect("logo.png decode in pool");
                    assert_eq!((img.width, img.height), (64, 64));
                    got_img = true;
                }
                NetEvent::NetworkLog(entry) => {
                    assert_eq!(entry.status, 200);
                    log_count += 1;
                }
                NetEvent::DownloadCompleted { .. }
                | NetEvent::JsFetchCompleted { .. }
                | NetEvent::FontLoaded { .. } => {}
            }
        }
        if got_page && got_img && log_count >= 2 {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(got_page && got_img);
    assert!(log_count >= 2);
}

#[test]
fn builtin_bench_100k_generates_diverse_bounded_html() {
    let res = fetch_url("uranium://bench-100k").expect("bench-100k must build");
    assert_eq!(res.status, 200);
    assert!(res.bytes > 200_000 && res.bytes < MAX_BODY_BYTES);
    assert!(res.html.contains("grid-template-columns: repeat(4, 1fr)"));
    assert!(res.html.contains("<svg"));
    assert!(res.html.contains("<table>"));

    let res1m = fetch_url("uranium://bench-1m").expect("bench-1m must build");
    assert_eq!(res1m.status, 200);
    assert!(res1m.bytes > 10_000_000);
    assert!(res1m.html.contains("Section 5210"));
}

#[test]
fn charset_decoding_handles_euc_kr_header_meta_css_and_bom() {
    let (euc_kr_bytes, _, _) = encoding_rs::EUC_KR.encode("한글 뉴스");
    let decoded_hdr = decode_html_bytes(&euc_kr_bytes, "text/html; charset=euc-kr");
    assert_eq!(decoded_hdr, "한글 뉴스");

    let mut meta_html = b"<html><head><meta http-equiv=\"Content-Type\" content=\"text/html; charset=ks_c_5601-1987\"></head><body>".to_vec();
    meta_html.extend_from_slice(&euc_kr_bytes);
    meta_html.extend_from_slice(b"</body></html>");
    let decoded_meta = decode_html_bytes(&meta_html, "text/html");
    assert!(decoded_meta.contains("한글 뉴스"));

    let mut css_bytes = b"@charset \"euc-kr\"; /* ".to_vec();
    css_bytes.extend_from_slice(&euc_kr_bytes);
    css_bytes.extend_from_slice(b" */ body { color: #fff; }");
    let decoded_css = decode_css_bytes(&css_bytes, "text/css");
    assert!(decoded_css.contains("한글 뉴스"));

    // UTF-16LE BOM takes precedence over header/meta.
    let mut utf16 = vec![0xFFu8, 0xFE];
    for unit in "<title>Uranium-238</title>".encode_utf16() {
        utf16.extend_from_slice(&unit.to_le_bytes());
    }
    assert_eq!(decode_html_bytes(&utf16, "text/html; charset=utf-8"), "<title>Uranium-238</title>");
}

#[test]
fn redirect_per_hop_cookies_and_scheme_blocking() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use crate::storage::CookieJar;

    // 1. 302 Set-Cookie on hop 0 must be sent on hop 1.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        for step in 0..2 {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            if step == 0 {
                let resp = "HTTP/1.1 302 Found\r\nLocation: /dest\r\nSet-Cookie: hop=yes; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = s.write_all(resp.as_bytes());
            } else {
                let ok = req.lines().any(|l| l.to_ascii_lowercase().starts_with("cookie:") && l.contains("hop=yes"));
                let body = if ok { "REDIRECT_COOKIE_OK" } else { "MISSING" };
                let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
                let _ = s.write_all(resp.as_bytes());
            }
        }
    });
    let jar = Arc::new(Mutex::new(CookieJar::in_memory()));
    let res = fetch_url_with_cookies(&format!("http://{addr}/start"), Some(&jar)).expect("redirect succeeds");
    assert_eq!(res.html, "REDIRECT_COOKIE_OK");
    assert!(res.url.ends_with("/dest"));
    handle.join().unwrap();

    // 2. Redirect from http:// to file:/// must be blocked.
    let blocker = TcpListener::bind("127.0.0.1:0").unwrap();
    let baddr = blocker.local_addr().unwrap();
    let bhandle = thread::spawn(move || {
        let (mut s, _) = blocker.accept().unwrap();
        let mut buf = [0u8; 1024];
        let _ = s.read(&mut buf);
        let _ = s.write_all(b"HTTP/1.1 302 Found\r\nLocation: file:///C:/Windows/win.ini\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    });
    let err = fetch_url(&format!("http://{baddr}/")).unwrap_err();
    assert!(matches!(err, NetError::Blocked(_)));
    bhandle.join().unwrap();
}

#[test]
fn view_source_normalization_and_download_mime_detection() {
    assert_eq!(
        normalize_url("VIEW-SOURCE:example.com/path"),
        "view-source:https://example.com/path"
    );
    assert_eq!(
        normalize_url("view-source:uranium://welcome"),
        "view-source:uranium://welcome"
    );
    assert!(looks_like_download(
        "text/plain",
        Some("attachment; filename=\"notes.txt\"")
    ));
    assert!(looks_like_download("application/zip", None));
    assert!(!looks_like_download("text/html; charset=utf-8", None));
}

#[test]
fn js_fetch_and_external_script_policy_respect_schemes_and_limits() {
    let srcs = vec![
        "uranium://async-helper.js".to_string(),
        "file:///C:/Windows/win.ini".to_string(),
    ];
    let (scripts, logs) = fetch_external_scripts_logged(7, "https://example.com/", &srcs, None);
    assert!(scripts.is_empty());
    assert_eq!(logs.len(), 2);
    assert!(logs.iter().all(|l| l.kind == "script" && l.status == 0 && l.error.is_some()));

    let (tw_scripts, tw_logs) = fetch_external_scripts_logged(
        7,
        "uranium://async-lab",
        &["uranium://async-helper.js".to_string()],
        None,
    );
    assert!(tw_scripts.contains_key("uranium://async-helper.js"));
    assert!(tw_logs.iter().any(|l| l.kind == "script" && l.status == 200));

    let req = crate::engine::JsFetchRequest {
        request_id: 42,
        url: "uranium://api/stats.json".to_string(),
        method: "GET".to_string(),
        headers: Vec::new(),
        body: None,
    };
    let (resp, log) = execute_js_fetch(7, "uranium://async-lab", &req, None);
    assert!(resp.ok);
    assert_eq!(resp.status, 200);
    assert_eq!(log.kind, "fetch");
    let body = resp.body.expect("builtin stats json body");
    assert!(body.contains("Uranium-238 Async Rust JS VM"));

    let bad_req = crate::engine::JsFetchRequest {
        request_id: 43,
        url: "uranium://api/stats.json".to_string(),
        method: "GET".to_string(),
        headers: Vec::new(),
        body: None,
    };
    let (blocked_resp, blocked_log) = execute_js_fetch(7, "https://example.com/", &bad_req, None);
    assert!(!blocked_resp.ok);
    assert!(blocked_resp.body.is_err());
    assert!(blocked_log.error.is_some());
}

#[test]
fn smart_omnibox_routing_data_uri_security_svg_rasterizer_and_http_4xx_headers() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    assert_eq!(normalize_url("localhost:8080/app"), "http://localhost:8080/app");
    assert_eq!(normalize_url("127.0.0.1:3000"), "http://127.0.0.1:3000");
    assert_eq!(normalize_url("[::1]:8000/test"), "http://[::1]:8000/test");
    assert_eq!(normalize_url("192.168.1.42:8080"), "http://192.168.1.42:8080");
    assert_eq!(normalize_url("rust-lang.org/learn"), "https://rust-lang.org/learn");
    assert_eq!(
        normalize_url("rust lang"),
        "https://html.duckduckgo.com/html/?q=rust+lang"
    );
    assert!(normalize_url("한글 검색").starts_with("https://html.duckduckgo.com/html/?q="));
    assert_eq!(
        normalize_url("wikipedia"),
        "https://html.duckduckgo.com/html/?q=wikipedia"
    );

    let data_svg = "data:image/svg+xml;utf8,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20viewBox%3D%220%200%2024%2024%22%3E%3Ccircle%20cx%3D%2212%22%20cy%3D%2212%22%20r%3D%228%22%20fill%3D%22%2338bdf8%22%2F%3E%3C%2Fsvg%3E";
    assert!(is_subresource_allowed("https://example.com/", data_svg));
    assert!(!is_subresource_allowed(
        "https://example.com/",
        "data:text/html,<script>alert(1)</script>"
    ));
    assert!(!is_link_navigation_allowed("https://example.com/", data_svg));

    let fetched_svg = fetch_bytes(data_svg).expect("data:image/svg+xml should decode");
    let decoded = decode_image_rgba(&fetched_svg.bytes).expect("SVG rasterizer must decode to RGBA");
    assert_eq!((decoded.width, decoded.height), (24, 24));
    let center_idx = ((12 * 24 + 12) * 4) as usize;
    assert_eq!(decoded.rgba[center_idx], 56);
    assert_eq!(decoded.rgba[center_idx + 1], 189);
    assert_eq!(decoded.rgba[center_idx + 2], 248);
    assert!(decoded.rgba[center_idx + 3] > 240);

    let svg_path = br##"<svg width="32" height="32" viewBox="0 0 32 32"><g transform="translate(2,2)"><path d="M2 2 L26 2 L26 26 Z" fill="#10b981"/></g></svg>"##;
    let dec_path = decode_image_rgba(svg_path).expect("path + <g transform> SVG must decode");
    assert_eq!((dec_path.width, dec_path.height), (32, 32));
    assert!(dec_path
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[1] > 150 && px[3] > 200));

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind 404 header server");
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        for i in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            assert!(req.contains("Mozilla/5.0"));
            assert!(req.contains("Accept-Language: ko-KR"));
            if i == 0 {
                assert!(!req.contains("Referer:"));
                let body = "<html><title>Custom 404</title><body><h1>Missing Page</h1></body></html>";
                let resp = format!(
                    "HTTP/1.1 404 Not Found\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            } else {
                assert!(req.contains(&format!("Referer: http://{addr}/missing")));
                assert!(!req.contains("#secret"));
                let body = "ok";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        }
    });

    let err_page = fetch_url(&format!("http://{addr}/missing")).expect("HTTP 404 HTML should render");
    assert_eq!(err_page.status, 404);
    assert!(err_page.html.contains("Missing Page"));

    let fetch_req = crate::engine::JsFetchRequest {
        request_id: 77,
        url: format!("http://{addr}/api"),
        method: "GET".to_string(),
        headers: Vec::new(),
        body: None,
    };
    let (resp, _) = execute_js_fetch(
        1,
        &format!("http://{addr}/missing#secret"),
        &fetch_req,
        None,
    );
    assert!(resp.ok);
    handle.join().unwrap();

    // Zero-alloc inline <style> @import scanner must ignore comments, <script>, and <template>.
    let html_with_inert = r#"
      <!-- <style>@import "comment.css";</style> -->
      <script>const x = "<style>@import 'script.css';</style>";</script>
      <template><style>@import "tpl.css";</style></template>
      <STYLE media="all">@import "real.css";</STYLE>
    "#;
    assert_eq!(
        super::http_client::extract_inline_style_imports(html_with_inert),
        vec!["real.css".to_string()]
    );
}
