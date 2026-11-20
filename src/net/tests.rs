use std::fs;
use std::thread;
use std::time::Duration;

use super::*;

#[test]
fn builtin_pages_load_with_metrics() {
    for url in [
        "twfwb://welcome",
        "twfwb://bench",
        "twfwb://arch",
        "twfwb://lab",
        "twfwb://search?q=bench",
    ] {
        let res = fetch_url(url).expect("built-in page must load");
        assert_eq!(res.status, 200);
        assert!(res.bytes > 200);
        assert!(res.html.contains("<!DOCTYPE html>"));
    }
    let lab = fetch_url("twfwb://lab").expect("twfwb://lab must load");
    assert!(lab.html.contains("repeat(3, 1fr)"));
    assert!(lab.html.contains("calc("));
    assert!(lab.html.contains("linear-gradient("));
    assert!(lab.html.contains("box-shadow:"));
    assert!(lab.html.contains("<svg"));
    assert!(lab.html.contains("overflow: auto"));
    assert!(lab.html.contains("type=\"checkbox\""));
    assert!(lab.html.contains("type=\"radio\""));
    assert!(lab.html.contains("<select"));

    let search = fetch_url("twfwb://search?q=lab&grid=on&mode=ultra&xss=%3Cscript%3E")
        .expect("search with form params should load");
    assert!(search.html.contains("grid=on"));
    assert!(search.html.contains("mode=ultra"));
    assert!(search.html.contains("&lt;script&gt;"));
    assert!(!search.html.contains("xss=<script>"));
}

#[test]
fn embedded_logo_png_fetches_and_decodes() {
    let res = fetch_bytes("twfwb://logo.png").expect("logo.png should fetch");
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
    assert_eq!(normalize_url(""), "twfwb://welcome");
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
        resolve_url("twfwb://welcome", "TWFWB://bench"),
        "twfwb://bench"
    );
}

#[test]
fn form_get_url_encodes_params() {
    let url = build_form_get_url(
        "twfwb://welcome",
        "twfwb://search",
        &[("q".to_string(), "한글 test&1".to_string())],
    );
    assert_eq!(url, "twfwb://search?q=%ED%95%9C%EA%B8%80+test%261");
}

#[test]
fn fetch_error_paths_and_error_page_escaping() {
    let missing_builtin = fetch_url("twfwb://does-not-exist");
    assert!(matches!(missing_builtin, Err(NetError::NotFound(_))));

    let missing_file = fetch_url("file:///C:/__twfwb_nonexistent_test_file_99999__.html");
    assert!(matches!(missing_file, Err(NetError::NotFound(_))));

    let err_html = render_error_page("https://bad.example/<script>", "err & \"quote\"");
    assert!(err_html.contains("&lt;script&gt;"));
    assert!(err_html.contains("err &amp; &quot;quote&quot;"));
}

#[test]
fn file_scheme_reads_local_file_and_strips_fragment_query() {
    let mut path = std::env::temp_dir();
    path.push("twfwb_net_test_sample.html");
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
        "twfwb://bench"
    ));
    assert!(!is_subresource_allowed(
        "https://example.com/page.html",
        "file:///C:/secret.css"
    ));
    assert!(!is_subresource_allowed(
        "http://example.com/page.html",
        "twfwb://logo.png"
    ));
    assert!(is_subresource_allowed(
        "twfwb://welcome",
        "twfwb://logo.png"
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
    let err = post_form_url("twfwb://search", &[("q".to_string(), "secret".to_string())]);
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
    pool.submit_page_load(1, 1, "twfwb://welcome".to_string(), true);
    pool.submit_image_load(
        1,
        1,
        "twfwb://welcome".to_string(),
        "twfwb://logo.png".to_string(),
        "twfwb://logo.png".to_string(),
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
                    assert_eq!(final_url, "twfwb://welcome");
                    assert_eq!(status, 200);
                    got_page = true;
                }
                NetEvent::ImageLoaded { src, result, .. } => {
                    assert_eq!(src, "twfwb://logo.png");
                    let img = result.expect("logo.png decode in pool");
                    assert_eq!((img.width, img.height), (64, 64));
                    got_img = true;
                }
                NetEvent::NetworkLog(entry) => {
                    assert_eq!(entry.status, 200);
                    log_count += 1;
                }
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
    let res = fetch_url("twfwb://bench-100k").expect("bench-100k must build");
    assert_eq!(res.status, 200);
    assert!(res.bytes > 200_000 && res.bytes < MAX_BODY_BYTES);
    assert!(res.html.contains("grid-template-columns: repeat(4, 1fr)"));
    assert!(res.html.contains("<svg"));
    assert!(res.html.contains("<table>"));
}
