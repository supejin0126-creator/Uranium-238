use std::cell::RefCell;
use std::rc::Rc;

use super::promise::is_callable;
use super::value::{HostContext, JsValue, ListenerTarget};
use super::vm::JsVm;
use crate::engine::arena::NodeId;
use crate::engine::css::Position;
use crate::engine::dom::DomTree;
use crate::engine::layout::{
    collect_select_options, find_node_box_with_scroll, is_non_text_input_type, FormFieldState,
};
use crate::engine::style::ComputedStyle;

pub fn eval_window_member(vm: &JsVm, prop: &str, host: &HostContext<'_>) -> JsValue {
    match prop {
        "window" | "self" | "globalThis" => JsValue::Window,
        "document" => JsValue::Document,
        "scrollY" | "pageYOffset" => JsValue::Number(host.page_scroll_y as f64),
        "scrollX" | "pageXOffset" => JsValue::Number(0.0),
        "innerWidth" => JsValue::Number(host.viewport_width as f64),
        "innerHeight" => JsValue::Number(host.viewport_height as f64),
        "setTimeout" => JsValue::GlobalFn("setTimeout"),
        "clearTimeout" => JsValue::GlobalFn("clearTimeout"),
        "setInterval" => JsValue::GlobalFn("setInterval"),
        "clearInterval" => JsValue::GlobalFn("clearInterval"),
        "requestAnimationFrame" => JsValue::GlobalFn("requestAnimationFrame"),
        "cancelAnimationFrame" => JsValue::GlobalFn("cancelAnimationFrame"),
        "queueMicrotask" => JsValue::GlobalFn("queueMicrotask"),
        "fetch" => JsValue::GlobalFn("fetch"),
        "scrollTo" | "scroll" => JsValue::GlobalFn("scrollTo"),
        "scrollBy" => JsValue::GlobalFn("scrollBy"),
        "matchMedia" => JsValue::GlobalFn("matchMedia"),
        "devicePixelRatio" => JsValue::Number(1.0),
        "location" => super::web_apis::make_location_object(host.document_url),
        "navigator" => super::web_apis::make_navigator_object(),
        "history" => super::web_apis::make_history_object(),
        other => vm.lookup_var(other).unwrap_or(JsValue::Undefined),
    }
}

pub fn set_window_member(vm: &mut JsVm, prop: &str, val: JsValue) -> bool {
    vm.global_env.borrow_mut().insert(prop.to_owned(), val);
    true
}

pub fn call_window_method(
    vm: &mut JsVm,
    method: &str,
    args: &[JsValue],
    host: &mut HostContext<'_>,
) -> Result<Option<JsValue>, String> {
    match method {
        "scrollTo" | "scroll" => {
            let y = parse_scroll_target_y(args, 0.0);
            let clamped = y.max(0.0);
            host.page_scroll_y = clamped;
            host.pending_scroll_y = Some(clamped);
            Ok(Some(JsValue::Undefined))
        }
        "scrollBy" => {
            let dy = parse_scroll_target_y(args, 0.0);
            let new_y = (host.page_scroll_y + dy).max(0.0);
            host.page_scroll_y = new_y;
            host.pending_scroll_y = Some(new_y);
            Ok(Some(JsValue::Undefined))
        }
        "addEventListener" => {
            let ev = args.first().map(JsValue::to_js_string).unwrap_or_default();
            if let Some(JsValue::Function(fid)) = args.get(1) {
                let list = vm
                    .listeners
                    .entry((ListenerTarget::Window, ev))
                    .or_default();
                if !list.contains(fid) {
                    list.push(*fid);
                }
            }
            Ok(Some(JsValue::Undefined))
        }
        "matchMedia" => {
            let q = args.first().map(JsValue::to_js_string).unwrap_or_default();
            Ok(Some(super::web_apis::make_match_media(
                &q,
                host.viewport_width,
                host.viewport_height,
            )))
        }
        "removeEventListener" => {
            let ev = args.first().map(JsValue::to_js_string).unwrap_or_default();
            if let Some(JsValue::Function(fid)) = args.get(1) {
                if let Some(list) = vm.listeners.get_mut(&(ListenerTarget::Window, ev)) {
                    list.retain(|x| x != fid);
                }
            }
            Ok(Some(JsValue::Undefined))
        }
        _ => Ok(None),
    }
}

pub fn parse_scroll_target_y(args: &[JsValue], default_y: f32) -> f32 {
    if let Some(JsValue::Object(obj)) = args.first() {
        for (k, v) in obj.borrow().iter() {
            if k == "top" || k == "y" {
                let n = v.to_number();
                if n.is_finite() {
                    return n as f32;
                }
            }
        }
        return default_y;
    }
    let n = args.get(1).map(JsValue::to_number).unwrap_or(f64::NAN);
    if n.is_finite() {
        n as f32
    } else {
        default_y
    }
}

pub fn make_bounding_client_rect(nid: NodeId, host: &HostContext<'_>) -> JsValue {
    let (Some(lr), Some(st), Some(so)) = (host.layout_root, host.styles, host.scroll_offsets)
    else {
        return zero_dom_rect();
    };
    let Some(info) = find_node_box_with_scroll(host.dom, st, lr, nid, so) else {
        return zero_dom_rect();
    };
    let fixed = is_node_or_ancestor_fixed(host.dom, st, nid);
    let vp_y = if fixed {
        info.rect.y
    } else {
        info.rect.y - host.page_scroll_y
    };
    let x = info.rect.x as f64;
    let y = vp_y as f64;
    let w = info.rect.width as f64;
    let h = info.rect.height as f64;
    JsValue::Object(Rc::new(RefCell::new(vec![
        ("x".to_owned(), JsValue::Number(x)),
        ("y".to_owned(), JsValue::Number(y)),
        ("top".to_owned(), JsValue::Number(y)),
        ("left".to_owned(), JsValue::Number(x)),
        ("right".to_owned(), JsValue::Number(x + w)),
        ("bottom".to_owned(), JsValue::Number(y + h)),
        ("width".to_owned(), JsValue::Number(w)),
        ("height".to_owned(), JsValue::Number(h)),
    ])))
}

pub fn scroll_element_into_view(nid: NodeId, args: &[JsValue], host: &mut HostContext<'_>) {
    let (Some(lr), Some(st), Some(so)) = (host.layout_root, host.styles, host.scroll_offsets)
    else {
        return;
    };
    if is_node_or_ancestor_fixed(host.dom, st, nid) {
        return;
    }
    let Some(info) = find_node_box_with_scroll(host.dom, st, lr, nid, so) else {
        return;
    };
    let mut block_align = "start".to_owned();
    match args.first() {
        Some(JsValue::Bool(false)) => block_align = "end".to_owned(),
        Some(JsValue::Object(obj)) => {
            for (k, v) in obj.borrow().iter() {
                if k == "block" {
                    block_align = v.to_js_string();
                }
            }
        }
        _ => {}
    }
    let target_y = match block_align.as_str() {
        "end" => (info.rect.y + info.rect.height - host.viewport_height).max(0.0),
        "center" => (info.rect.y + info.rect.height * 0.5 - host.viewport_height * 0.5).max(0.0),
        _ => info.rect.y.max(0.0),
    };
    host.page_scroll_y = target_y;
    host.pending_scroll_y = Some(target_y);
}

#[inline]
fn zero_dom_rect() -> JsValue {
    JsValue::Object(Rc::new(RefCell::new(vec![
        ("x".to_owned(), JsValue::Number(0.0)),
        ("y".to_owned(), JsValue::Number(0.0)),
        ("top".to_owned(), JsValue::Number(0.0)),
        ("left".to_owned(), JsValue::Number(0.0)),
        ("right".to_owned(), JsValue::Number(0.0)),
        ("bottom".to_owned(), JsValue::Number(0.0)),
        ("width".to_owned(), JsValue::Number(0.0)),
        ("height".to_owned(), JsValue::Number(0.0)),
    ])))
}

#[inline]
fn is_node_or_ancestor_fixed(dom: &DomTree, styles: &[ComputedStyle], nid: NodeId) -> bool {
    let mut cur = Some(nid);
    while let Some(id) = cur {
        if styles.get(id.0).is_some_and(|s| s.position == Position::Fixed) {
            return true;
        }
        cur = dom.get(id).and_then(|n| n.parent);
    }
    false
}

#[inline]
pub fn filter_callable_arg(val: Option<&JsValue>) -> Option<JsValue> {
    val.cloned().filter(is_callable)
}

pub fn camel_to_kebab(s: &str) -> String {
    if s == "cssFloat" {
        return "float".to_owned();
    }
    let mut out = String::with_capacity(s.len() + 4);
    for ch in s.chars() {
        if ch.is_ascii_uppercase() {
            out.push('-');
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

pub(super) fn sync_controls_under(host: &mut HostContext<'_>, root: NodeId) {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if let Some(el) = host.dom.node(id).as_element() {
            let tag = el.tag.clone();
            let ty = el.attr("type").unwrap_or("text").to_owned();
            let val = el.attr("value").unwrap_or("").to_owned();
            let placeholder = el.attr("placeholder").unwrap_or("").to_owned();
            let is_checked = el.attr("checked").is_some();
            if tag == "textarea" {
                let text = host.dom.collect_text(id);
                let cursor = text.chars().count();
                host.form_values.entry(id).or_insert(FormFieldState {
                    value: text,
                    cursor,
                    is_textarea: true,
                    is_password: false,
                    placeholder,
                });
            } else if tag == "input" {
                if (ty.eq_ignore_ascii_case("checkbox") || ty.eq_ignore_ascii_case("radio")) && is_checked {
                    host.checked_nodes.insert(id);
                } else if !is_non_text_input_type(&ty) {
                    let cursor = val.chars().count();
                    host.form_values.entry(id).or_insert(FormFieldState {
                        value: val,
                        cursor,
                        is_textarea: false,
                        is_password: ty.eq_ignore_ascii_case("password"),
                        placeholder,
                    });
                }
            } else if tag == "select" {
                let (opts, init_idx) = collect_select_options(host.dom, id);
                if !opts.is_empty() {
                    host.select_values.entry(id).or_insert(init_idx);
                }
            }
        }
        let mut c = host.dom.node(id).last_child;
        while let Some(cid) = c {
            stack.push(cid);
            c = host.dom.node(cid).prev_sibling;
        }
    }
}
