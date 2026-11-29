use crate::net::escape_html;

use super::BrowserStorage;

impl BrowserStorage {
    /// Generate the HTML page for `uranium://bookmarks`.
    pub fn render_bookmarks_html(&self) -> String {
        let mut rows = String::new();
        if self.bookmarks.is_empty() {
            rows.push_str(
                r#"<tr><td colspan="3">저장된 북마크가 없습니다. 주소창의 ★ 버튼이나 Ctrl+D로 북마크를 추가하세요.</td></tr>"#,
            );
        } else {
            for (idx, b) in self.bookmarks.iter().rev().enumerate() {
                let safe_url = escape_html(&b.url);
                let safe_title = escape_html(&b.title);
                rows.push_str(&format!(
                    "<tr><td>#{}</td><td>{}</td><td><a href=\"{}\">{}</a></td></tr>\n",
                    idx + 1,
                    safe_title,
                    safe_url,
                    safe_url
                ));
            }
        }

        format!(
            r#"<!DOCTYPE html>
<html>
<head>
  <title>Uranium-238 Bookmarks — 북마크</title>
  <style>
    :root {{ --bg: #0b1120; --surface: #111c33; --border: #334155; --accent: #f59e0b; --link: #38bdf8; }}
    body {{ background-color: var(--bg); color: #e2e8f0; margin: 0; padding: 28px; font-size: 14px; }}
    .header {{ background-color: var(--surface); border: 1px solid var(--accent); border-radius: 12px; padding: 20px; margin-bottom: 18px; }}
    h1 {{ color: #fbbf24; font-size: 24px; margin: 0 0 8px 0; }}
    .nav {{ display: flex; gap: 12px; margin-top: 12px; }}
    .nav a {{ color: #ffffff; background-color: #1e293b; border: 1px solid var(--border); padding: 7px 14px; border-radius: 6px; font-weight: bold; }}
    .nav a:hover {{ background-color: #2563eb; }}
    table {{ width: 100%; background-color: var(--surface); border: 1px solid var(--border); border-radius: 8px; }}
    th {{ background-color: #1e293b; color: #f8fafc; padding: 10px 12px; font-weight: bold; }}
    td {{ padding: 10px 12px; border-top: 1px solid #1e293b; color: #cbd5e1; }}
    tr:hover {{ background-color: #172542; }}
    td a {{ color: var(--link); }}
  </style>
</head>
<body>
  <div class="header">
    <h1>★ 북마크 (Saved Bookmarks — {})</h1>
    <p>Ctrl+D 또는 주소창의 ★ 버튼으로 현재 페이지를 즉시 북마크에 추가/해제할 수 있습니다.</p>
    <div class="nav">
      <a href="uranium://welcome">홈으로 (Welcome)</a>
      <a href="uranium://history">방문 기록 (History)</a>
      <a href="uranium://bench">벤치마크 (Bench)</a>
    </div>
  </div>
  <table>
    <thead>
      <tr><th>#</th><th>제목 (Title)</th><th>URL</th></tr>
    </thead>
    <tbody>
      {rows}
    </tbody>
  </table>
</body>
</html>"#,
            self.bookmarks.len()
        )
    }

    /// Generate the HTML page for `uranium://history`.
    pub fn render_history_html(&self) -> String {
        let mut rows = String::new();
        if self.history.is_empty() {
            rows.push_str(r#"<tr><td colspan="3">방문 기록이 비어 있습니다.</td></tr>"#);
        } else {
            for (idx, h) in self.history.iter().rev().enumerate() {
                let safe_url = escape_html(&h.url);
                let safe_title = escape_html(&h.title);
                rows.push_str(&format!(
                    "<tr><td>#{}</td><td>{}</td><td><a href=\"{}\">{}</a></td></tr>\n",
                    idx + 1,
                    safe_title,
                    safe_url,
                    safe_url
                ));
            }
        }

        format!(
            r#"<!DOCTYPE html>
<html>
<head>
  <title>Uranium-238 History — 방문 기록</title>
  <style>
    :root {{ --bg: #0b1120; --surface: #111c33; --border: #334155; --accent: #38bdf8; }}
    body {{ background-color: var(--bg); color: #e2e8f0; margin: 0; padding: 28px; font-size: 14px; }}
    .header {{ background-color: var(--surface); border: 1px solid var(--accent); border-radius: 12px; padding: 20px; margin-bottom: 18px; }}
    h1 {{ color: var(--accent); font-size: 24px; margin: 0 0 8px 0; }}
    .nav {{ display: flex; gap: 12px; margin-top: 12px; }}
    .nav a {{ color: #ffffff; background-color: #1e293b; border: 1px solid var(--border); padding: 7px 14px; border-radius: 6px; font-weight: bold; }}
    .nav a:hover {{ background-color: #2563eb; }}
    table {{ width: 100%; background-color: var(--surface); border: 1px solid var(--border); border-radius: 8px; }}
    th {{ background-color: #1e293b; color: #f8fafc; padding: 10px 12px; font-weight: bold; }}
    td {{ padding: 10px 12px; border-top: 1px solid #1e293b; color: #cbd5e1; }}
    tr:hover {{ background-color: #172542; }}
    td a {{ color: var(--accent); }}
  </style>
</head>
<body>
  <div class="header">
    <h1>방문 기록 (Browsing History — {})</h1>
    <p>최근 방문한 페이지가 최신순으로 저장됩니다.</p>
    <div class="nav">
      <a href="uranium://welcome">홈으로 (Welcome)</a>
      <a href="uranium://bookmarks">북마크 (Bookmarks)</a>
      <a href="uranium://arch">아키텍처 (Arch)</a>
    </div>
  </div>
  <table>
    <thead>
      <tr><th>#</th><th>페이지 제목 (Title)</th><th>URL</th></tr>
    </thead>
    <tbody>
      {rows}
    </tbody>
  </table>
</body>
</html>"#,
            self.history.len()
        )
    }

    /// Generate the HTML page for `uranium://storage` showing persisted `localStorage` entries.
    pub fn render_storage_html(&self) -> String {
        let entries = self.list_local(None);
        let mut rows = String::new();
        if entries.is_empty() {
            rows.push_str(r#"<tr><td colspan="3">저장된 Web Storage 항목이 없습니다.</td></tr>"#);
        } else {
            for (origin, key, val) in &entries {
                rows.push_str(&format!(
                    "<tr><td>{}</td><td>{}</td><td>{}</td></tr>\n",
                    escape_html(origin),
                    escape_html(key),
                    escape_html(val),
                ));
            }
        }
        format!(
            r#"<!DOCTYPE html><html><head><title>Uranium-238 Storage — Web Storage</title>
<style>body {{ background: #0b1120; color: #e2e8f0; margin: 0; padding: 28px; font-size: 13px; }}
.header {{ background: #111c33; border: 1px solid #38bdf8; border-radius: 10px; padding: 18px; margin-bottom: 16px; }}
h1 {{ color: #38bdf8; font-size: 22px; margin: 0 0 8px 0; }}
table {{ width: 100%; background: #111c33; border: 1px solid #334155; border-radius: 8px; }}
th {{ background: #1e293b; color: #f8fafc; padding: 9px 10px; }}
td {{ padding: 8px 10px; border-top: 1px solid #1e293b; color: #cbd5e1; }}</style></head>
<body><div class="header"><h1>Web Storage (localStorage — {} keys)</h1>
<p>오리진별로 격리 저장되는 영속 키-값 저장소입니다.</p></div>
<table><thead><tr><th>Origin</th><th>Key</th><th>Value</th></tr></thead><tbody>{rows}</tbody></table></body></html>"#,
            entries.len()
        )
    }
}
