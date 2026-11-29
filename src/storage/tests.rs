use std::env;
use std::fs;

use super::{now_epoch_secs, BrowserStorage};

#[test]
fn bookmarks_and_history_persist_across_reopen() {
    let mut dir = env::temp_dir();
    dir.push(format!(
        "uranium_storage_test_{}_{}",
        std::process::id(),
        now_epoch_secs()
    ));
    let _ = fs::remove_dir_all(&dir);

    {
        let mut store = BrowserStorage::open_in(dir.clone());
        assert!(store.toggle_bookmark("uranium://welcome", "홈\t제목\n줄바꿈"));
        assert!(store.is_bookmarked("uranium://welcome"));
        store.record_visit("uranium://welcome", "Welcome <Test>");
        store.record_visit("uranium://bench", "Bench");
    }

    let reloaded = BrowserStorage::open_in(dir.clone());
    assert_eq!(reloaded.bookmarks().len(), 1);
    assert_eq!(reloaded.bookmarks()[0].title, "홈\t제목\n줄바꿈");
    assert_eq!(reloaded.history().len(), 2);

    let b_html = reloaded.render_bookmarks_html();
    assert!(b_html.contains("uranium://welcome"));
    let h_html = reloaded.render_history_html();
    assert!(h_html.contains("Welcome &lt;Test&gt;"));

    let mut mutable = reloaded;
    assert!(!mutable.toggle_bookmark("uranium://welcome", ""));
    assert!(!mutable.is_bookmarked("uranium://welcome"));
    mutable.clear_history();
    assert!(mutable.history().is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cookie_jar_parsing_matching_security_and_persistence() {
    use super::CookieJar;

    let mut dir = env::temp_dir();
    dir.push(format!(
        "uranium_cookie_test_{}_{}",
        std::process::id(),
        now_epoch_secs()
    ));
    let _ = fs::remove_dir_all(&dir);

    let base_now = 1_700_000_000u64;
    {
        let mut jar = CookieJar::in_memory();
        jar.store_set_cookie_at(
            "https://sub.example.com/app/page",
            "sid=abc123; Domain=example.com; Path=/app; Secure; HttpOnly; Max-Age=3600",
            base_now,
        );
        jar.store_set_cookie_at(
            "https://sub.example.com/app/deep/page",
            "deep=xyz; Path=/app/deep",
            base_now,
        );
        // Domain mismatch must be ignored.
        jar.store_set_cookie_at(
            "https://example.com/",
            "evil=1; Domain=other.com",
            base_now,
        );
        // CR/LF header injection must be ignored.
        jar.store_set_cookie_at(
            "https://example.com/",
            "bad=1\r\nX-Injected: true",
            base_now,
        );
        // Plain HTTP must not receive `Secure` cookie `sid`.
        assert_eq!(
            jar.cookie_header_for_url_at("http://sub.example.com/app/deep/item", base_now + 10)
                .as_deref(),
            Some("deep=xyz")
        );
        // HTTPS sends both sorted by most-specific path first.
        assert_eq!(
            jar.cookie_header_for_url_at("https://sub.example.com/app/deep/item", base_now + 10)
                .as_deref(),
            Some("deep=xyz; sid=abc123")
        );
        // Past Expires must delete or skip storing.
        jar.store_set_cookie_at(
            "https://sub.example.com/app/page",
            "expired=no; Expires=Wed, 21 Oct 2015 07:28:00 GMT",
            base_now,
        );
        assert_eq!(jar.len(), 2);
        // Max-Age=0 expires and deletes existing cookie.
        jar.store_set_cookie_at(
            "https://sub.example.com/app/page",
            "sid=; Domain=example.com; Path=/app; Max-Age=0",
            base_now + 20,
        );
        assert_eq!(jar.len(), 1);
    }

    // Persistent non-session cookies survive BrowserStorage reopen; session cookies do not.
    {
        let store = BrowserStorage::open_in(dir.clone());
        let cookies = store.cookies();
        let mut jar = cookies.lock().expect("cookie lock");
        jar.store_set_cookie(
            "http://localhost:8080/login",
            "persist=ok; Path=/; Max-Age=86400",
        );
        jar.store_set_cookie("http://localhost:8080/login", "session=temp; Path=/");
    }

    let reopened = BrowserStorage::open_in(dir.clone());
    let snap = reopened.cookie_snapshot();
    assert_eq!(snap.len(), 1);
    assert_eq!(snap[0].name, "persist");
    assert_eq!(snap[0].value, "ok");
    reopened.clear_cookies();
    assert!(reopened.cookie_snapshot().is_empty());

    // Malformed / invalid cookies.tsv rows (bad path without leading '/', control chars) are ignored on load.
    let future_exp = now_epoch_secs() + 3600;
    let bad_tsv = format!(
        "example.com\tno-slash\t1\t0\t0\t{future_exp}\tbad_path\t1\n\
         evil.com\\r\\n\t/\t1\t0\t0\t{future_exp}\tbad_dom\t1\n\
         good.example.com\t/\t1\t0\t0\t{future_exp}\tok\tval\n"
    );
    fs::write(dir.join("cookies.tsv"), bad_tsv.as_bytes()).unwrap();
    let validated = BrowserStorage::open_in(dir.clone());
    let snap2 = validated.cookie_snapshot();
    assert_eq!(snap2.len(), 1);
    assert_eq!(snap2[0].name, "ok");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn web_storage_origin_scoping_persistence_and_download_sanitization() {
    use super::{
        origin_for_url, sanitize_download_filename, unique_download_path, DownloadEntry,
        DownloadStatus,
    };

    assert_eq!(origin_for_url("https://Example.COM:8443/path?a=1"), "https://example.com:8443");
    assert_eq!(origin_for_url("uranium://bench/sub"), "uranium://bench");
    assert_eq!(origin_for_url("file:///C:/test.html"), "file://local");

    assert_eq!(
        sanitize_download_filename(
            "https://example.com/files/report.pdf?dl=1",
            Some("attachment; filename=\"../../bad\\name?.pdf\""),
            None
        ),
        "name_.pdf"
    );
    assert_eq!(
        sanitize_download_filename("https://example.com/...", None, Some("../override:name.txt")),
        "override_name.txt"
    );
    assert_eq!(
        sanitize_download_filename("https://example.com/con.txt", None, None),
        "_con.txt"
    );
    assert_eq!(
        sanitize_download_filename("https://example.com/file", None, Some("LPT1")),
        "_LPT1"
    );

    let mut dir = env::temp_dir();
    dir.push(format!(
        "uranium_web_storage_test_{}_{}",
        std::process::id(),
        now_epoch_secs()
    ));
    let _ = fs::remove_dir_all(&dir);

    {
        let mut store = BrowserStorage::open_in(dir.clone());
        assert!(store.set_local("https://a.example/page1", "theme", "dark\t1\nline"));
        assert!(store.set_local("https://b.example/page2", "theme", "light"));
        assert!(!store.set_local("https://a.example/", "bad\nkey", "v"));
        assert_eq!(store.get_local("https://a.example/other", "theme"), Some("dark\t1\nline"));
        assert_eq!(store.get_local("https://b.example/", "theme"), Some("light"));

        // Batch replace_local_origin validates keys/values and saves in one atomic write.
        store.replace_local_origin(
            "https://c.example/path",
            vec![
                ("k1".to_string(), "v1".to_string()),
                ("bad\nkey".to_string(), "skip".to_string()),
                ("k2".to_string(), "v2".to_string()),
            ],
        );
        assert_eq!(store.get_local("https://c.example/", "k1"), Some("v1"));
        assert_eq!(store.get_local("https://c.example/", "k2"), Some("v2"));
        assert_eq!(store.get_local("https://c.example/", "bad\nkey"), None);

        let dl_dir = dir.join("downloads");
        let p1 = unique_download_path(&dl_dir, "archive.zip");
        fs::write(&p1, b"zip1").unwrap();
        let p2 = unique_download_path(&dl_dir, "archive.zip");
        assert!(p2.file_name().unwrap().to_string_lossy().contains("(1)"));

        let dl_id1 = store.next_download_id();
        let dl_id2 = store.next_download_id();
        assert_ne!(dl_id1, dl_id2);
        assert!(dl_id2 > dl_id1);

        store.record_download(DownloadEntry {
            id: dl_id1,
            url: "https://example.com/archive.zip".to_string(),
            filename: "archive.zip".to_string(),
            saved_path: p1.display().to_string(),
            bytes: 4,
            mime: "application/zip".to_string(),
            status: DownloadStatus::Completed,
            epoch_s: now_epoch_secs(),
            error: None,
        });
    }

    let reopened = BrowserStorage::open_in(dir.clone());
    assert_eq!(reopened.get_local("https://a.example/", "theme"), Some("dark\t1\nline"));
    assert_eq!(reopened.get_local("https://b.example/", "theme"), Some("light"));
    assert_eq!(reopened.downloads().len(), 1);
    assert_eq!(reopened.downloads()[0].filename, "archive.zip");
    assert!(reopened.render_downloads_html().contains("archive.zip"));
    assert!(reopened.render_storage_html().contains("https://a.example"));

    let _ = fs::remove_dir_all(&dir);
}
