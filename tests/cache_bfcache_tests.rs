use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use uranium_238::engine::DisplayCommand;
use uranium_238::net::{
    canonical_url, cookie_fingerprint, fetch_bytes_with_cache, fetch_url_with_cache,
    is_link_navigation_allowed, post_form_url_with_cookies, CacheControl, HttpCache,
};
use uranium_238::shell::{BrowserShell, BFCACHE_MAX_ENTRIES, CHROME_TOP_HEIGHT};
use uranium_238::storage::CookieJar;

fn read_request(stream: &mut TcpStream) -> (String, String, String) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let (mut raw, mut buf) = (Vec::with_capacity(2048), [0u8; 1024]);
    loop {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.windows(4).any(|w| w == b"\r\n\r\n") || raw.len() > 16384 {
                    break;
                }
            }
        }
    }
    let text = String::from_utf8_lossy(&raw).into_owned();
    let mut parts = text.lines().next().unwrap_or("").split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let path = parts.next().unwrap_or("/").to_string();
    (method, path, text)
}

fn header_value(req_text: &str, target: &str) -> Option<String> {
    req_text.lines().skip(1).find_map(|line| {
        let (k, v) = line.split_once(':')?;
        k.trim().eq_ignore_ascii_case(target).then(|| v.trim().to_string())
    })
}

fn spawn_server<F>(max_reqs: usize, handler: F) -> (String, Arc<AtomicUsize>, thread::JoinHandle<()>)
where
    F: Fn(usize, &str, &str, &str) -> Vec<u8> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);
    let handle = thread::spawn(move || {
        for idx in 0..max_reqs {
            let Ok((mut stream, _)) = listener.accept() else { break; };
            let (method, path, req_text) = read_request(&mut stream);
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let _ = stream.write_all(&handler(idx, &method, &path, &req_text));
        }
    });
    (base, hits, handle)
}

fn http_resp(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 {status}\r\n").into_bytes();
    for (k, v) in headers {
        out.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
    }
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("Content-Length")) && !status.starts_with("304") {
        out.extend_from_slice(format!("Content-Length: {}\r\n", body.len()).as_bytes());
    }
    out.extend_from_slice(b"Connection: close\r\n\r\n");
    out.extend_from_slice(body);
    out
}

#[test]
fn http_cache_max_age_hit_skips_network_and_evicts_lru() {
    let (base, hits, srv) = spawn_server(4, |_, _, path, _| match path {
        "/fresh" => http_resp(
            "200 OK",
            &[("Content-Type", "text/html"), ("Cache-Control", "public, max-age=60")],
            b"<html><title>Fresh</title><body>CachedMaxAge</body></html>",
        ),
        "/other" => http_resp(
            "200 OK",
            &[("Content-Type", "text/html"), ("Cache-Control", "max-age=60")],
            b"<html><body>OtherPageData</body></html>",
        ),
        "/third" => http_resp(
            "200 OK",
            &[("Content-Type", "text/html"), ("Expires", "Wed, 21 Oct 2099 07:28:00 GMT")],
            b"<html><body>ThirdViaExpires</body></html>",
        ),
        _ => http_resp("404 Not Found", &[], b"missing"),
    });

    let cache = HttpCache::with_limits(4096, 2);
    assert!(fetch_url_with_cache(&format!("{base}/fresh"), None, &cache).unwrap().html.contains("CachedMaxAge"));
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Fragment differs but canonical URL matches; must serve immediately without hitting server.
    assert!(fetch_url_with_cache(&format!("{base}/fresh#sec"), None, &cache).unwrap().html.contains("CachedMaxAge"));
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Touch /fresh after /other so /other becomes LRU, then fetch /third (Expires) -> evicts /other.
    let _ = fetch_url_with_cache(&format!("{base}/other"), None, &cache).unwrap();
    let _ = fetch_url_with_cache(&format!("{base}/fresh"), None, &cache).unwrap();
    assert!(fetch_url_with_cache(&format!("{base}/third"), None, &cache).unwrap().html.contains("ThirdViaExpires"));
    assert!(fetch_url_with_cache(&format!("{base}/third"), None, &cache).unwrap().html.contains("ThirdViaExpires"));
    assert_eq!(hits.load(Ordering::SeqCst), 3);

    let _ = fetch_url_with_cache(&format!("{base}/other"), None, &cache).unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 4);
    let st = cache.stats();
    assert_eq!(st.entries, 2);
    assert!(st.evictions >= 2);
    assert_eq!(canonical_url("HTTP://Example.COM/a?x=1#frag"), "http://example.com/a?x=1");
    let cc = CacheControl::parse(&["private, must-revalidate, max-age=42"]);
    assert!(cc.is_private && cc.must_revalidate && cc.max_age == Some(42));
    srv.join().unwrap();
}

#[test]
fn http_cache_etag_304_and_last_modified_304_refresh_metadata_and_preserve_body() {
    let (base, hits, srv) = spawn_server(4, |_, _, path, req| match path {
        "/etag" => {
            if let Some(inm) = header_value(req, "If-None-Match") {
                assert_eq!(inm, "\"v1\"");
                http_resp("304 Not Modified", &[("ETag", "\"v1\""), ("Cache-Control", "max-age=120")], b"")
            } else {
                http_resp(
                    "200 OK",
                    &[("Content-Type", "text/html"), ("ETag", "\"v1\""), ("Cache-Control", "no-cache")],
                    b"<html><title>ETagDoc</title><body>PreservedETagBody</body></html>",
                )
            }
        }
        "/lm" => {
            if let Some(ims) = header_value(req, "If-Modified-Since") {
                assert_eq!(ims, "Wed, 21 Oct 2015 07:28:00 GMT");
                http_resp("304 Not Modified", &[("Cache-Control", "max-age=60")], b"")
            } else {
                http_resp(
                    "200 OK",
                    &[
                        ("Content-Type", "application/octet-stream"),
                        ("Last-Modified", "Wed, 21 Oct 2015 07:28:00 GMT"),
                        ("Cache-Control", "max-age=0"),
                    ],
                    b"\x01\x02BINARY_LM_BODY\xff",
                )
            }
        }
        _ => http_resp("404 Not Found", &[], b"no"),
    });

    let cache = HttpCache::new();
    assert!(fetch_url_with_cache(&format!("{base}/etag"), None, &cache).unwrap().html.contains("PreservedETagBody"));
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // no-cache triggers If-None-Match; 304 preserves body & updates max-age=120 so 3rd call hits cache.
    assert!(fetch_url_with_cache(&format!("{base}/etag"), None, &cache).unwrap().html.contains("PreservedETagBody"));
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    assert_eq!(cache.stats().revalidations, 1);

    assert!(fetch_url_with_cache(&format!("{base}/etag"), None, &cache).unwrap().html.contains("PreservedETagBody"));
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    assert_eq!(cache.stats().hits, 1);

    // Last-Modified + If-Modified-Since + binary non-UTF8 body preservation
    assert_eq!(fetch_bytes_with_cache(&format!("{base}/lm"), None, &cache).unwrap().bytes, b"\x01\x02BINARY_LM_BODY\xff");
    assert_eq!(fetch_bytes_with_cache(&format!("{base}/lm"), None, &cache).unwrap().bytes, b"\x01\x02BINARY_LM_BODY\xff");
    assert_eq!(hits.load(Ordering::SeqCst), 4);
    assert_eq!(cache.stats().revalidations, 2);
    srv.join().unwrap();
}

#[test]
fn http_cache_never_caches_no_store_set_cookie_post_and_isolates_cookie_fingerprints() {
    let (base, hits, srv) = spawn_server(9, |_, method, path, req| match (method, path) {
        ("GET", "/nostore") => http_resp("200 OK", &[("Content-Type", "text/html"), ("Cache-Control", "no-store, max-age=60")], b"<html><body>NoStore</body></html>"),
        ("GET", "/setcookie") => http_resp(
            "200 OK",
            &[("Content-Type", "text/html"), ("Cache-Control", "max-age=60"), ("Set-Cookie", "auth=secret; Path=/")],
            b"<html><body>WithSetCookie</body></html>",
        ),
        ("POST", "/submit") => http_resp("200 OK", &[("Content-Type", "text/html"), ("Cache-Control", "max-age=60")], b"<html><body>PostResult</body></html>"),
        ("GET", "/user") => {
            let ck = header_value(req, "Cookie").unwrap_or_else(|| "anon".to_string());
            http_resp("200 OK", &[("Content-Type", "text/html"), ("Cache-Control", "private, max-age=60")], format!("<html><body>User:{ck}</body></html>").as_bytes())
        }
        _ => http_resp("404 Not Found", &[], b"no"),
    });

    let cache = HttpCache::new();
    let _ = fetch_url_with_cache(&format!("{base}/nostore"), None, &cache).unwrap();
    let _ = fetch_url_with_cache(&format!("{base}/nostore"), None, &cache).unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    assert_eq!(cache.stats().stores, 0);

    let jar = Arc::new(Mutex::new(CookieJar::in_memory()));
    let _ = fetch_url_with_cache(&format!("{base}/setcookie"), Some(&jar), &cache).unwrap();
    let _ = fetch_url_with_cache(&format!("{base}/setcookie"), Some(&jar), &cache).unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 4);
    assert_eq!(cache.stats().stores, 0);

    let _ = post_form_url_with_cookies(&format!("{base}/submit"), &[("k".into(), "v".into())], Some(&jar)).unwrap();
    let _ = post_form_url_with_cookies(&format!("{base}/submit"), &[("k".into(), "v".into())], Some(&jar)).unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 6);

    let user_url = format!("{base}/user");
    let jar_users = Arc::new(Mutex::new(CookieJar::in_memory()));
    jar_users.lock().unwrap().store_set_cookie(&user_url, "sid=alice; Path=/");
    assert!(fetch_url_with_cache(&user_url, Some(&jar_users), &cache).unwrap().html.contains("User:sid=alice"));
    assert!(fetch_url_with_cache(&user_url, Some(&jar_users), &cache).unwrap().html.contains("User:sid=alice"));
    assert_eq!(hits.load(Ordering::SeqCst), 7, "Alice 2nd request hits cache");

    jar_users.lock().unwrap().store_set_cookie(&user_url, "sid=bob; Path=/");
    assert!(fetch_url_with_cache(&user_url, Some(&jar_users), &cache).unwrap().html.contains("User:sid=bob"));
    assert_eq!(hits.load(Ordering::SeqCst), 8, "Bob MUST miss Alice cache entry");

    jar_users.lock().unwrap().clear();
    assert!(fetch_url_with_cache(&user_url, Some(&jar_users), &cache).unwrap().html.contains("User:anon"));
    assert_eq!(hits.load(Ordering::SeqCst), 9, "Anon MUST miss Alice/Bob entries");
    assert_ne!(cookie_fingerprint(Some("sid=alice")), cookie_fingerprint(Some("sid=bob")));
    assert_eq!(cookie_fingerprint(None), 0);
    srv.join().unwrap();
}

#[test]
fn shell_bfcache_instant_back_forward_scroll_zoom_js_async_and_reload_invalidation() {
    let a_hits = Arc::new(AtomicUsize::new(0));
    let b_hits = Arc::new(AtomicUsize::new(0));
    let (a_srv, b_srv) = (Arc::clone(&a_hits), Arc::clone(&b_hits));

    let (base, _, srv) = spawn_server(4, move |_, _, path, _| match path {
        "/a" => {
            let n = a_srv.fetch_add(1, Ordering::SeqCst) + 1;
            let body = format!(
                r#"<!DOCTYPE html><html><head><title>Page A #{n}</title></head><body>
                <h1>ServerRender:{n}</h1><div id="js_box">initial</div>
                <div style="height: 2200px;">Tall A</div>
                <script>setTimeout(function(){{ document.getElementById("js_box").textContent = "TimerTick:1"; }}, 10);</script>
                </body></html>"#
            );
            http_resp("200 OK", &[("Content-Type", "text/html; charset=utf-8"), ("Cache-Control", "no-store")], body.as_bytes())
        }
        "/b" => {
            let n = b_srv.fetch_add(1, Ordering::SeqCst) + 1;
            let body = format!(r#"<!DOCTYPE html><html><head><title>B#{n}</title></head><body><h1>Page B Body #{n}</h1><div style="height:1800px;">Tall B</div></body></html>"#);
            http_resp("200 OK", &[("Content-Type", "text/html; charset=utf-8"), ("Cache-Control", "no-store")], body.as_bytes())
        }
        _ => http_resp("404 Not Found", &[], b"missing"),
    });

    let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    let (url_a, url_b) = (format!("{base}/a"), format!("{base}/b"));

    shell.navigate(&url_a);
    assert_eq!(a_hits.load(Ordering::SeqCst), 1);
    shell.pump_js_and_network(20);
    assert!(shell.active().doc.display_list().iter().any(|c| matches!(c, DisplayCommand::Text { text, .. } if text.contains("TimerTick:1"))));

    shell.active_mut().doc.eval_js("document.getElementById('js_box').textContent = 'LiveMutatedState';").unwrap();
    shell.handle_scroll_at(200.0, CHROME_TOP_HEIGHT + 100.0, -360.0);
    let saved_scroll_a = shell.active().scroll_y;
    assert!(saved_scroll_a > 100.0);
    shell.zoom_in();
    let saved_zoom_a = shell.active().zoom;
    assert!((saved_zoom_a - 1.1).abs() < 0.005);

    shell.navigate(&url_b);
    assert_eq!(b_hits.load(Ordering::SeqCst), 1);
    shell.zoom_out();
    shell.handle_scroll_at(200.0, CHROME_TOP_HEIGHT + 100.0, -120.0);
    let saved_scroll_b = shell.active().scroll_y;

    // Back -> restores /a from BFCache instantaneously without network fetch or HTML re-parse.
    assert!(shell.go_back());
    assert_eq!(shell.active().url, url_a);
    assert_eq!(a_hits.load(Ordering::SeqCst), 1);
    assert!((shell.active().scroll_y - saved_scroll_a).abs() < 0.5);
    assert!((shell.active().zoom - saved_zoom_a).abs() < 0.005);
    assert!(shell.active().doc.display_list().iter().any(|c| matches!(c, DisplayCommand::Text { text, .. } if text.contains("LiveMutatedState"))));
    assert_eq!(shell.active().bfcache.stats().hits, 1);

    shell.active_mut().doc.eval_js("setTimeout(function(){ document.getElementById('js_box').textContent = 'AfterRestoreTimer'; }, 5);").unwrap();
    shell.pump_js_and_network(15);
    assert!(shell.active().doc.display_list().iter().any(|c| matches!(c, DisplayCommand::Text { text, .. } if text.contains("AfterRestoreTimer"))));

    assert!(shell.go_forward());
    assert_eq!(shell.active().url, url_b);
    assert_eq!(b_hits.load(Ordering::SeqCst), 1);
    assert!((shell.active().scroll_y - saved_scroll_b).abs() < 0.5);

    shell.reload();
    assert_eq!(b_hits.load(Ordering::SeqCst), 2, "reload MUST bypass BFCache and hit server");
    assert!(!shell.active().bfcache.has_url(&url_b));
    assert!(shell.active().doc.display_list().iter().any(|c| matches!(c, DisplayCommand::Text { text, .. } if text.contains("Page B Body #2"))));
    drop(srv);
}

#[test]
fn bfcache_respects_lru_cap_50k_dom_limit_reload_http_invalidation_and_security() {
    let mut shell = BrowserShell::new("uranium://bench-100k", 1280.0, 800.0);
    assert!(shell.active().doc.dom_node_count() > 50_000);
    shell.navigate("uranium://welcome");
    assert_eq!(shell.active().bfcache.len(), 0);
    assert_eq!(shell.active().bfcache.stats().skips_large_dom, 1);

    let mut tab_shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    for i in 1..=8 {
        tab_shell.navigate(&format!("uranium://search?q=p{i}"));
    }
    assert_eq!(tab_shell.active().bfcache.len(), BFCACHE_MAX_ENTRIES);
    assert!(!tab_shell.active().bfcache.has_url("uranium://welcome"));
    assert!(!tab_shell.active().bfcache.has_url("uranium://search?q=p1"));
    assert!(tab_shell.active().bfcache.has_url("uranium://search?q=p7"));

    tab_shell.new_tab("uranium://arch");
    assert_eq!(tab_shell.active().bfcache.len(), 0);
    assert!(!tab_shell.go_back(), "new tab must not inherit tab 0 BFCache or history");

    // Reload invalidates/revalidates HTTP cache (ETag 304 -> max-age bypass check + fresh 200).
    let (base, hits, srv) = spawn_server(3, |idx, _, _, req| {
        if idx == 1 && header_value(req, "If-None-Match").as_deref() == Some("\"r1\"") {
            http_resp("304 Not Modified", &[("ETag", "\"r1\""), ("Cache-Control", "max-age=60")], b"")
        } else {
            let body = format!("<html><body>ReloadVer:{}</body></html>", idx + 1);
            http_resp("200 OK", &[("Content-Type", "text/html"), ("Cache-Control", "max-age=60"), ("ETag", "\"r1\"")], body.as_bytes())
        }
    });
    let mut rshell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
    let target = format!("{base}/cached");
    rshell.navigate(&target);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    rshell.reload();
    assert_eq!(hits.load(Ordering::SeqCst), 2, "reload with ETag must revalidate via If-None-Match");

    assert!(!is_link_navigation_allowed(&target, "uranium://welcome"));
    assert!(!is_link_navigation_allowed(&target, "file:///C:/Windows/win.ini"));
    drop(srv);
}
