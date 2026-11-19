use std::env;
use std::fs;

use super::{now_epoch_secs, BrowserStorage};

#[test]
fn bookmarks_and_history_persist_across_reopen() {
    let mut dir = env::temp_dir();
    dir.push(format!(
        "twfwb_storage_test_{}_{}",
        std::process::id(),
        now_epoch_secs()
    ));
    let _ = fs::remove_dir_all(&dir);

    {
        let mut store = BrowserStorage::open_in(dir.clone());
        assert!(store.toggle_bookmark("twfwb://welcome", "홈\t제목\n줄바꿈"));
        assert!(store.is_bookmarked("twfwb://welcome"));
        store.record_visit("twfwb://welcome", "Welcome <Test>");
        store.record_visit("twfwb://bench", "Bench");
    }

    let reloaded = BrowserStorage::open_in(dir.clone());
    assert_eq!(reloaded.bookmarks().len(), 1);
    assert_eq!(reloaded.bookmarks()[0].title, "홈\t제목\n줄바꿈");
    assert_eq!(reloaded.history().len(), 2);

    let b_html = reloaded.render_bookmarks_html();
    assert!(b_html.contains("twfwb://welcome"));
    let h_html = reloaded.render_history_html();
    assert!(h_html.contains("Welcome &lt;Test&gt;"));

    let mut mutable = reloaded;
    assert!(!mutable.toggle_bookmark("twfwb://welcome", ""));
    assert!(!mutable.is_bookmarked("twfwb://welcome"));
    mutable.clear_history();
    assert!(mutable.history().is_empty());

    let _ = fs::remove_dir_all(&dir);
}
