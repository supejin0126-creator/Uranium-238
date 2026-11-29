//! MCP browser tool definitions and handlers backed by `BrowserShell` & `PageDocument`.

use crate::engine::arena::NodeId;
use crate::engine::css::{Display, Visibility};
use crate::engine::dom::{DomTree, ElementData, NodeKind};
use crate::engine::{InputKey, PageDocument};
use crate::net;
use crate::shell::BrowserShell;

use super::json::JsonValue;

const DEFAULT_SNAPSHOT_NODES: usize = 120;
const MAX_SNAPSHOT_NODES: usize = 500;
const MAX_SNAPSHOT_SCAN: usize = 50_000;

pub enum ToolError {
    InvalidParams(String),
    Execution(String),
}

pub fn tool_definitions() -> JsonValue {
    JsonValue::Array(vec![
        tool_spec(
            "browser_navigate",
            "Navigate to a URL or move through history (back/forward/reload) using HTTP cache and BFCache.",
            vec![
                ("url", "string", "Target URL (required when action is omitted or 'goto')."),
                ("action", "string", "Optional action: 'goto', 'back', 'forward', or 'reload'."),
            ],
            vec![],
        ),
        tool_spec(
            "browser_snapshot",
            "Extract the current page's semantic/accessibility outline and interactive elements (links, buttons, inputs with node_id, id, text, selector).",
            vec![("max_nodes", "integer", "Max semantic/interactive entries to return (default 120, max 500).")],
            vec![],
        ),
        tool_spec(
            "browser_click",
            "Click an element by node:<id>, #id, id, CSS selector, or interactive label; fires JS click, activates controls, submits forms, or follows links.",
            vec![("selector_or_id", "string", "Element node:<id>, #id, bare id, CSS selector, or visible label.")],
            vec!["selector_or_id"],
        ),
        tool_spec(
            "browser_type",
            "Focus a text input or textarea, enter text, fire input/change events, and optionally submit the form.",
            vec![
                ("selector_or_id", "string", "Target input/textarea node:<id>, #id, bare id, or CSS selector."),
                ("text", "string", "Text to enter."),
                ("clear", "boolean", "Clear existing value before typing (default true)."),
                ("submit", "boolean", "Submit enclosing form after typing (default false)."),
            ],
            vec!["selector_or_id", "text"],
        ),
        tool_spec(
            "browser_eval",
            "Evaluate ES6+ JavaScript in the active page VM and return serialized output and console logs.",
            vec![("js_code", "string", "JavaScript expression or statements to execute.")],
            vec!["js_code"],
        ),
        tool_spec(
            "browser_metrics",
            "Return current page DOM node count, layout/display stats, microsecond/millisecond pipeline timings, and HTTP cache counters.",
            vec![],
            vec![],
        ),
    ])
}

fn tool_spec(
    name: &str,
    description: &str,
    props: Vec<(&str, &str, &str)>,
    required: Vec<&str>,
) -> JsonValue {
    let prop_entries = props
        .into_iter()
        .map(|(k, ty, desc)| {
            (
                k.to_owned(),
                JsonValue::obj(vec![
                    ("type", JsonValue::str(ty)),
                    ("description", JsonValue::str(desc)),
                ]),
            )
        })
        .collect();
    let req_arr = required.into_iter().map(JsonValue::str).collect();
    JsonValue::obj(vec![
        ("name", JsonValue::str(name)),
        ("description", JsonValue::str(description)),
        (
            "inputSchema",
            JsonValue::obj(vec![
                ("type", JsonValue::str("object")),
                ("properties", JsonValue::Object(prop_entries)),
                ("required", JsonValue::Array(req_arr)),
            ]),
        ),
    ])
}

pub fn call_tool(
    shell: &mut BrowserShell,
    name: &str,
    args: &JsonValue,
) -> Result<JsonValue, ToolError> {
    match name {
        "browser_navigate" => tool_navigate(shell, args),
        "browser_snapshot" => tool_snapshot(shell, args),
        "browser_click" => tool_click(shell, args),
        "browser_type" => tool_type(shell, args),
        "browser_eval" => tool_eval(shell, args),
        "browser_metrics" => Ok(tool_metrics(shell)),
        _ => Err(ToolError::InvalidParams(format!("Unknown tool: {name}"))),
    }
}

fn tool_navigate(shell: &mut BrowserShell, args: &JsonValue) -> Result<JsonValue, ToolError> {
    let action = args.get("action").and_then(JsonValue::as_str).unwrap_or("goto");
    let mut moved = true;
    match action {
        "back" => moved = shell.go_back(),
        "forward" => moved = shell.go_forward(),
        "reload" => shell.reload(),
        "goto" => {
            let url = args
                .get("url")
                .and_then(JsonValue::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ToolError::InvalidParams("browser_navigate requires non-empty 'url'".to_owned()))?;
            shell.navigate(url);
        }
        other => {
            return Err(ToolError::InvalidParams(format!(
                "Invalid browser_navigate action '{other}' (expected goto|back|forward|reload)"
            )));
        }
    }
    shell.active_mut().doc.tick_js();
    let tab = shell.active();
    Ok(JsonValue::obj(vec![
        ("action", JsonValue::str(action)),
        ("moved", JsonValue::Bool(moved)),
        ("url", JsonValue::str(tab.url.clone())),
        ("title", JsonValue::str(tab.title.clone())),
        ("status", JsonValue::uint(tab.status_code as u64)),
        ("dom_nodes", JsonValue::uint(tab.doc.dom_node_count() as u64)),
        ("history_len", JsonValue::uint(tab.history.len() as u64)),
        ("can_go_back", JsonValue::Bool(tab.can_go_back())),
        ("can_go_forward", JsonValue::Bool(tab.can_go_forward())),
    ]))
}

fn tool_snapshot(shell: &BrowserShell, args: &JsonValue) -> Result<JsonValue, ToolError> {
    let max_nodes = args
        .get("max_nodes")
        .and_then(JsonValue::as_u64)
        .map(|n| (n as usize).clamp(1, MAX_SNAPSHOT_NODES))
        .unwrap_or(DEFAULT_SNAPSHOT_NODES);
    let tab = shell.active();
    let doc = &tab.doc;
    let dom = doc.dom();
    let styles = doc.styles();

    let mut outline = Vec::new();
    let mut interactive = Vec::new();
    let mut scanned = 0usize;
    let mut truncated = false;
    let mut stack = vec![dom.root];

    while let Some(nid) = stack.pop() {
        scanned += 1;
        if scanned > MAX_SNAPSHOT_SCAN || (outline.len() >= max_nodes && interactive.len() >= max_nodes) {
            truncated = true;
            break;
        }
        let node = dom.node(nid);
        if let NodeKind::Element(el) = &node.kind {
            if matches!(
                el.tag.as_str(),
                "head" | "script" | "style" | "template" | "noscript" | "defs" | "symbol"
            ) {
                continue;
            }
            if let Some(st) = styles.get(nid.0) {
                if st.display == Display::None || st.visibility != Visibility::Visible {
                    continue;
                }
            }
            if interactive.len() < max_nodes && is_interactive_elem(el) {
                interactive.push(build_interactive_entry(doc, dom, nid, el));
            }
            if outline.len() < max_nodes && is_semantic_outline_tag(&el.tag) {
                let text = compact_text(&dom.collect_text(nid), 180);
                if !text.is_empty() {
                    outline.push(JsonValue::obj(vec![
                        ("node_id", JsonValue::uint(nid.0 as u64)),
                        ("tag", JsonValue::str(el.tag.clone())),
                        ("role", JsonValue::str(semantic_role(el))),
                        ("text", JsonValue::str(text)),
                    ]));
                }
            }
        }
        // Push children in reverse so DFS visits in document order.
        let mut child = node.last_child;
        while let Some(cid) = child {
            stack.push(cid);
            child = dom.node(cid).prev_sibling;
        }
    }

    Ok(JsonValue::obj(vec![
        ("url", JsonValue::str(tab.url.clone())),
        ("title", JsonValue::str(tab.title.clone())),
        ("status", JsonValue::uint(tab.status_code as u64)),
        ("dom_nodes", JsonValue::uint(doc.dom_node_count() as u64)),
        ("truncated", JsonValue::Bool(truncated)),
        ("outline", JsonValue::Array(outline)),
        ("interactive", JsonValue::Array(interactive)),
    ]))
}

fn tool_click(shell: &mut BrowserShell, args: &JsonValue) -> Result<JsonValue, ToolError> {
    let query = args
        .get("selector_or_id")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolError::InvalidParams("browser_click requires 'selector_or_id'".to_owned()))?;

    let (nid, tag, is_submit, raw_href) = {
        let doc = &shell.active().doc;
        let nid = resolve_target_node(doc, query)
            .ok_or_else(|| ToolError::Execution(format!("Element not found for '{query}'")))?;
        let dom = doc.dom();
        let el = dom
            .node(NodeId(nid))
            .as_element()
            .ok_or_else(|| ToolError::Execution(format!("Node {nid} is not an element")))?;
        let tag = el.tag.clone();
        let is_submit = is_submit_control(dom, NodeId(nid), el);
        let raw_href = find_anchor_href(dom, NodeId(nid));
        (nid, tag, is_submit, raw_href)
    };

    let mut navigated = false;
    let prevent_default = {
        let doc = &mut shell.active_mut().doc;
        doc.focus_node(Some(nid));
        let ev = doc.dispatch_js_event(nid, "click");
        doc.tick_js();
        if !ev.prevent_default {
            doc.activate_control(nid);
        }
        ev.prevent_default
    };

    if !prevent_default {
        if is_submit {
            let sub = trigger_form_submit_event_or_build(&mut shell.active_mut().doc, nid);
            if let Some(sub) = sub {
                shell.submit_form(sub);
                navigated = true;
            }
        } else if let Some(href) = raw_href {
            let page_url = shell.active().url.clone();
            let base = shell.active().effective_base_url().to_owned();
            let resolved = net::resolve_url(&base, &href);
            if !net::is_link_navigation_allowed(&page_url, &resolved) {
                return Err(ToolError::Execution(format!(
                    "Navigation blocked by security policy: {page_url} -> {resolved}"
                )));
            }
            shell.navigate(&resolved);
            navigated = true;
        }
    }

    let tab = shell.active();
    Ok(JsonValue::obj(vec![
        ("clicked_node_id", JsonValue::uint(nid as u64)),
        ("tag", JsonValue::str(tag)),
        ("prevent_default", JsonValue::Bool(prevent_default)),
        ("navigated", JsonValue::Bool(navigated)),
        ("url", JsonValue::str(tab.url.clone())),
        ("title", JsonValue::str(tab.title.clone())),
    ]))
}

fn tool_type(shell: &mut BrowserShell, args: &JsonValue) -> Result<JsonValue, ToolError> {
    let query = args
        .get("selector_or_id")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolError::InvalidParams("browser_type requires 'selector_or_id'".to_owned()))?;
    let text = args
        .get("text")
        .and_then(JsonValue::as_str)
        .ok_or_else(|| ToolError::InvalidParams("browser_type requires string 'text'".to_owned()))?;
    let clear = args.get("clear").and_then(JsonValue::as_bool).unwrap_or(true);
    let submit = args.get("submit").and_then(JsonValue::as_bool).unwrap_or(false);

    let nid = resolve_target_node(&shell.active().doc, query)
        .ok_or_else(|| ToolError::Execution(format!("Element not found for '{query}'")))?;

    let (value_after, form_sub) = {
        let doc = &mut shell.active_mut().doc;
        doc.focus_node(Some(nid));
        if !doc.focused_is_text_input() {
            return Err(ToolError::Execution(format!(
                "Element {nid} ('{query}') is not a text input or textarea"
            )));
        }
        if clear {
            let existing_len = doc
                .form_value_str(nid)
                .map(|s| s.chars().count())
                .unwrap_or(0);
            let _ = doc.handle_focused_key(InputKey::End);
            for _ in 0..existing_len {
                let _ = doc.handle_focused_key(InputKey::Backspace);
            }
        }
        for ch in text.chars() {
            let _ = doc.handle_focused_text_input(ch);
        }
        doc.dispatch_js_event(nid, "input");
        doc.dispatch_js_event(nid, "change");
        doc.tick_js();
        let val = doc.form_value_str(nid).unwrap_or("").to_owned();
        let sub = if submit {
            trigger_form_submit_event_or_build(doc, nid)
                .or_else(|| doc.handle_focused_key(InputKey::Enter))
        } else {
            None
        };
        (val, sub)
    };

    let submitted = if let Some(sub) = form_sub {
        shell.submit_form(sub);
        true
    } else {
        false
    };

    let tab = shell.active();
    Ok(JsonValue::obj(vec![
        ("node_id", JsonValue::uint(nid as u64)),
        ("value", JsonValue::str(value_after)),
        ("submitted", JsonValue::Bool(submitted)),
        ("url", JsonValue::str(tab.url.clone())),
        ("title", JsonValue::str(tab.title.clone())),
    ]))
}

fn tool_eval(shell: &mut BrowserShell, args: &JsonValue) -> Result<JsonValue, ToolError> {
    let code = args
        .get("js_code")
        .and_then(JsonValue::as_str)
        .ok_or_else(|| ToolError::InvalidParams("browser_eval requires string 'js_code'".to_owned()))?;
    let doc = &mut shell.active_mut().doc;
    let res = doc.eval_js(code);
    doc.tick_js();
    let logs = doc
        .console_logs()
        .iter()
        .rev()
        .take(20)
        .rev()
        .map(|entry| {
            JsonValue::obj(vec![
                ("level", JsonValue::str(format!("{:?}", entry.level))),
                ("message", JsonValue::str(entry.message.clone())),
            ])
        })
        .collect();
    match res {
        Ok(value) => Ok(JsonValue::obj(vec![
            ("ok", JsonValue::Bool(true)),
            ("value", JsonValue::str(value)),
            ("console_logs", JsonValue::Array(logs)),
        ])),
        Err(err) => Ok(JsonValue::obj(vec![
            ("ok", JsonValue::Bool(false)),
            ("error", JsonValue::str(err)),
            ("console_logs", JsonValue::Array(logs)),
        ])),
    }
}

fn tool_metrics(shell: &BrowserShell) -> JsonValue {
    let tab = shell.active();
    let m = tab.doc.metrics();
    let cache = net::http_cache_stats();
    JsonValue::obj(vec![
        ("url", JsonValue::str(tab.url.clone())),
        ("title", JsonValue::str(tab.title.clone())),
        ("dom_nodes", JsonValue::uint(m.dom_nodes as u64)),
        ("layout_boxes", JsonValue::uint(m.layout_boxes as u64)),
        ("display_commands", JsonValue::uint(m.display_commands as u64)),
        ("content_height_px", JsonValue::Number(tab.doc.content_height() as f64)),
        ("fetch_us", JsonValue::uint(tab.fetch_us)),
        ("html_parse_us", JsonValue::uint(m.html_parse_us)),
        ("css_parse_us", JsonValue::uint(m.css_parse_us)),
        ("style_us", JsonValue::uint(m.style_us)),
        ("layout_us", JsonValue::uint(m.layout_us)),
        ("display_list_us", JsonValue::uint(m.display_list_us)),
        ("total_us", JsonValue::uint(m.total_us)),
        ("total_ms", JsonValue::Number((m.total_us as f64) / 1000.0)),
        ("http_cache_hits", JsonValue::uint(cache.hits)),
        ("http_cache_revalidations", JsonValue::uint(cache.revalidations)),
        ("http_cache_misses", JsonValue::uint(cache.misses)),
    ])
}

fn resolve_target_node(doc: &PageDocument, query: &str) -> Option<usize> {
    let dom = doc.dom();
    if let Some(raw_num) = query.strip_prefix("node:").or_else(|| {
        query.bytes().all(|b| b.is_ascii_digit()).then_some(query)
    }) {
        if let Ok(id) = raw_num.parse::<usize>() {
            if id < dom.node_count() && dom.node(NodeId(id)).as_element().is_some() {
                return Some(id);
            }
        }
    }
    if let Some(bare_id) = query.strip_prefix('#') {
        if !bare_id.is_empty()
            && !bare_id.contains(|c: char| c.is_ascii_whitespace() || matches!(c, '.' | '[' | '>' | '+' | '~' | ':' | ','))
        {
            if let Some(nid) = dom.find_by_id(bare_id) {
                return Some(nid.0);
            }
        }
    }
    if let Some(nid) = dom.find_by_id(query) {
        return Some(nid.0);
    }
    if let Some(nid) = doc.query_selector_first(query) {
        return Some(nid);
    }
    // Fallback: match visible label of interactive elements case-insensitively.
    for raw in 0..dom.node_count() {
        let nid = NodeId(raw);
        let Some(el) = dom.node(nid).as_element() else { continue };
        if !is_interactive_elem(el) {
            continue;
        }
        let label = compact_text(&dom.collect_text(nid), 120);
        if label.eq_ignore_ascii_case(query)
            || el.attr("aria-label").is_some_and(|a| a.eq_ignore_ascii_case(query))
            || el.attr("value").is_some_and(|v| v.eq_ignore_ascii_case(query))
        {
            return Some(raw);
        }
    }
    None
}

fn is_interactive_elem(el: &ElementData) -> bool {
    matches!(el.tag.as_str(), "button" | "input" | "textarea" | "select")
        || (el.tag == "a" && el.attr("href").is_some())
        || el.attr("onclick").is_some()
        || el
            .attr("role")
            .is_some_and(|r| matches!(r.to_ascii_lowercase().as_str(), "button" | "link" | "textbox"))
}

fn is_semantic_outline_tag(tag: &str) -> bool {
    matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "li" | "nav" | "main" | "article" | "header" | "footer")
}

fn semantic_role(el: &ElementData) -> &str {
    if let Some(role) = el.attr("role") {
        return role;
    }
    match el.tag.as_str() {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "heading",
        "nav" => "navigation",
        "main" => "main",
        "header" => "banner",
        "footer" => "contentinfo",
        "article" => "article",
        "a" => "link",
        "button" => "button",
        "input" | "textarea" => "textbox",
        "select" => "combobox",
        "li" => "listitem",
        _ => "text",
    }
}

fn build_interactive_entry(
    doc: &PageDocument,
    dom: &DomTree,
    nid: NodeId,
    el: &ElementData,
) -> JsonValue {
    let id_attr = el.id.as_deref().unwrap_or("");
    let selector = if !id_attr.is_empty() {
        format!("#{id_attr}")
    } else if let Some(name) = el.attr("name") {
        format!("{}[name=\"{name}\"]", el.tag)
    } else {
        format!("node:{}", nid.0)
    };
    let text = compact_text(&dom.collect_text(nid), 120);
    let val = doc
        .form_value_str(nid.0)
        .or_else(|| el.attr("value"))
        .unwrap_or("");
    let mut fields = vec![
        ("node_id", JsonValue::uint(nid.0 as u64)),
        ("tag", JsonValue::str(el.tag.clone())),
        ("role", JsonValue::str(semantic_role(el))),
        ("selector", JsonValue::str(selector)),
    ];
    if !id_attr.is_empty() {
        fields.push(("id", JsonValue::str(id_attr)));
    }
    if !text.is_empty() {
        fields.push(("text", JsonValue::str(text)));
    }
    if let Some(href) = el.attr("href") {
        fields.push(("href", JsonValue::str(href)));
    }
    if let Some(ty) = el.attr("type") {
        fields.push(("input_type", JsonValue::str(ty)));
    }
    if let Some(name) = el.attr("name") {
        fields.push(("name", JsonValue::str(name)));
    }
    if !val.is_empty() {
        fields.push(("value", JsonValue::str(val)));
    }
    if doc.is_node_checked(nid.0) {
        fields.push(("checked", JsonValue::Bool(true)));
    }
    JsonValue::obj(fields)
}

fn trigger_form_submit_event_or_build(
    doc: &mut PageDocument,
    nid: usize,
) -> Option<crate::engine::FormSubmission> {
    let form_id = find_enclosing_form(doc.dom(), NodeId(nid));
    if let Some(fid) = form_id {
        let ev = doc.dispatch_js_event(fid.0, "submit");
        doc.tick_js();
        if ev.prevent_default {
            return None;
        }
    }
    doc.submit_form_for_node(nid)
}

fn find_enclosing_form(dom: &DomTree, nid: NodeId) -> Option<NodeId> {
    let mut cur = Some(nid);
    while let Some(id) = cur {
        if dom.node(id).as_element().is_some_and(|p| p.tag == "form") {
            return Some(id);
        }
        cur = dom.node(id).parent;
    }
    None
}

fn is_submit_control(dom: &DomTree, nid: NodeId, el: &ElementData) -> bool {
    if el.tag == "input" {
        return el.attr("type").is_some_and(|t| t.eq_ignore_ascii_case("submit"));
    }
    if el.tag == "button" {
        let is_submit_type = el
            .attr("type")
            .map(|t| t.eq_ignore_ascii_case("submit"))
            .unwrap_or(true);
        if !is_submit_type {
            return false;
        }
        let mut cur = dom.node(nid).parent;
        while let Some(pid) = cur {
            if dom.node(pid).as_element().is_some_and(|p| p.tag == "form") {
                return true;
            }
            cur = dom.node(pid).parent;
        }
    }
    false
}

fn find_anchor_href(dom: &DomTree, nid: NodeId) -> Option<String> {
    let mut cur = Some(nid);
    while let Some(id) = cur {
        if let Some(el) = dom.node(id).as_element() {
            if el.tag == "a" {
                if let Some(href) = el.attr("href") {
                    return Some(href.to_owned());
                }
            }
        }
        cur = dom.node(id).parent;
    }
    None
}

fn compact_text(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev_ws = true;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
            if out.chars().count() >= max_chars {
                break;
            }
        }
    }
    out.trim().to_owned()
}
