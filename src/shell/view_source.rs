use std::fmt::Write as _;

use crate::net;

use super::BrowserShell;

/// Renders raw HTML source with line numbers into a syntax-friendly built-in page.
pub(super) fn render_view_source_html(source_url: &str, raw_html: &str) -> String {
    let safe_url = net::escape_html(source_url);
    let mut lines_html = String::with_capacity(raw_html.len() * 2 + 256);
    let mut line_count = 0usize;
    for (idx, line) in raw_html.lines().enumerate() {
        line_count = idx + 1;
        let escaped = net::escape_html(line);
        let _ = writeln!(
            lines_html,
            "<span class=\"ln\">{:>4} | </span><span class=\"src\">{escaped}</span>",
            idx + 1
        );
    }
    if line_count == 0 {
        lines_html.push_str("<span class=\"ln\">   1 | </span><span class=\"src\">(empty document)</span>");
        line_count = 1;
    }

    format!(
        r#"<!DOCTYPE html><html><head><title>view-source:{safe_url}</title>
<style>
  body {{ background: #0b1120; color: #e2e8f0; margin: 0; padding: 20px; font-size: 13px; }}
  .head {{ background: #111c33; border: 1px solid #334155; border-radius: 8px; padding: 14px 16px; margin-bottom: 14px; }}
  h1 {{ margin: 0 0 6px 0; font-size: 16px; color: #38bdf8; }}
  .meta {{ color: #94a3b8; font-size: 12px; }}
  pre.code {{ background: #060b16; border: 1px solid #1e293b; border-radius: 8px; padding: 14px; white-space: pre-wrap; margin: 0; }}
  .ln {{ color: #64748b; }}
  .src {{ color: #e2e8f0; }}
</style></head><body>
  <div class="head">
    <h1>Page Source: {safe_url}</h1>
    <div class="meta">{line_count} lines · {} bytes</div>
  </div>
  <pre class="code">{lines_html}</pre>
</body></html>"#,
        raw_html.len()
    )
}

impl BrowserShell {
    /// Opens a new tab displaying line-numbered HTML source for the active tab (`Ctrl+U`).
    pub fn open_view_source_tab(&mut self) {
        let source_url = self.active().url.clone();
        let raw_html = self.active().raw_html.clone();
        let vs_url = if source_url.starts_with("view-source:") {
            source_url.clone()
        } else {
            format!("view-source:{source_url}")
        };
        let rendered = render_view_source_html(&source_url, &raw_html);
        let (cw, ch) = self.layout_dimensions_for(1.0);
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let tab = super::TabState::new_empty(id, &vs_url, cw, ch);
        self.tabs.push(tab);
        self.active_tab = self.tabs.len() - 1;
        self.apply_loaded_html(self.active_tab, vs_url, rendered, String::new(), 0, 200, false, cw, ch);
        self.sync_address_bar_to_active_tab();
        self.clear_selection();
        self.refresh_find_matches();
    }

    pub(super) fn try_load_view_source_sync(
        &mut self,
        tab_idx: usize,
        view_source_url: &str,
    ) -> Option<(String, String, String, u64, u16)> {
        let inner = view_source_url.strip_prefix("view-source:")?;
        let target = net::normalize_url(inner);
        if target.starts_with("view-source:") {
            return Some((
                view_source_url.to_string(),
                net::render_error_page(view_source_url, "Nested view-source: URLs are not supported."),
                String::new(),
                0,
                400,
            ));
        }
        let cookies = self.storage.cookies();
        let (final_url, raw, _, fetch_us, status) =
            if let Some(virtual_html) = self.virtual_storage_html(&target) {
                (target, virtual_html, String::new(), 0, 200)
            } else {
                let res = net::fetch_url_with_cookies(&target, Some(&cookies));
                self.finish_sync_fetch(
                    self.tabs[tab_idx].id,
                    "GET",
                    "view-source",
                    &target,
                    res,
                    &cookies,
                )
            };
        let vs_final = format!("view-source:{final_url}");
        let html = render_view_source_html(&final_url, &raw);
        Some((vs_final, html, String::new(), fetch_us, status))
    }
}
