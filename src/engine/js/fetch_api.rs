use std::cell::RefCell;
use std::rc::Rc;

use super::json::json_parse;
use super::promise::{alloc_rejected_promise, alloc_resolved_promise, resolve_promise};
use super::value::{JsValue, MAX_JS_STRING_BYTES, MAX_PENDING_FETCHES};
use super::vm::{HostContext, JsVm};
use crate::engine::{JsFetchRequest, JsFetchResponse};

#[derive(Debug, Clone)]
pub struct JsResponseObj {
    pub ok: bool,
    pub status: u16,
    pub status_text: String,
    pub url: String,
    pub headers: Rc<RefCell<Vec<(String, String)>>>,
    pub body: String,
    pub body_used: bool,
}

pub fn eval_fetch_call(vm: &mut JsVm, args: &[JsValue]) -> JsValue {
    let Some(raw_url) = args.first().filter(|v| !v.is_nullish()) else {
        return alloc_rejected_promise(vm, JsValue::Str("TypeError: fetch requires a URL".to_owned()));
    };
    let url = raw_url.to_js_string();
    if url.trim().is_empty() {
        return alloc_rejected_promise(vm, JsValue::Str("TypeError: fetch requires a non-empty URL".to_owned()));
    }
    if vm.scheduler.pending_fetches.len() >= MAX_PENDING_FETCHES {
        return alloc_rejected_promise(
            vm,
            JsValue::Str(format!("RangeError: Maximum pending fetch limit ({MAX_PENDING_FETCHES}) exceeded")),
        );
    }

    let mut method = "GET".to_owned();
    let mut headers = Vec::new();
    let mut body = None;

    if let Some(JsValue::Object(opts)) = args.get(1) {
        for (k, v) in opts.borrow().iter() {
            match k.as_str() {
                "method" if !v.is_nullish() => {
                    let m = v.to_js_string().trim().to_ascii_uppercase();
                    if !m.is_empty() {
                        method = m;
                    }
                }
                "headers" => collect_headers_arg(v, &mut headers),
                "body" if !v.is_nullish() => {
                    let s = v.to_js_string();
                    if s.len() > MAX_JS_STRING_BYTES {
                        return alloc_rejected_promise(
                            vm,
                            JsValue::Str("RangeError: Request body exceeds maximum size".to_owned()),
                        );
                    }
                    body = Some(s);
                }
                _ => {}
            }
        }
    }

    let pid = vm.alloc_pending_promise();
    let request_id = vm.scheduler.alloc_fetch_id();
    vm.scheduler.pending_fetches.insert(request_id, pid);
    vm.scheduler.pending_fetch_queue.push(JsFetchRequest {
        request_id,
        url,
        method,
        headers,
        body,
    });
    JsValue::Promise(pid)
}

pub fn complete_fetch_and_drain(
    vm: &mut JsVm,
    request_id: u64,
    response: JsFetchResponse,
    host: &mut HostContext<'_>,
) -> bool {
    let Some(pid) = vm.scheduler.pending_fetches.remove(&request_id) else {
        return false;
    };
    match response.body {
        Ok(text) => {
            let resp_val = JsValue::Response(Rc::new(RefCell::new(JsResponseObj {
                ok: response.ok,
                status: response.status,
                status_text: response.status_text,
                url: response.url,
                headers: Rc::new(RefCell::new(response.headers)),
                body: text,
                body_used: false,
            })));
            resolve_promise(vm, pid, resp_val);
        }
        Err(err) => {
            super::promise::reject_promise(vm, pid, JsValue::Str(err));
        }
    }
    vm.steps = 0;
    vm.drain_microtasks(host);
    host.dom_mutated || host.pending_scroll_y.is_some()
}

pub fn new_headers_value(args: &[JsValue]) -> JsValue {
    let mut hdrs = Vec::new();
    if let Some(init) = args.first() {
        collect_headers_arg(init, &mut hdrs);
    }
    JsValue::Headers(Rc::new(RefCell::new(hdrs)))
}

pub fn eval_response_member(target: &JsValue, prop: &str) -> Option<JsValue> {
    match target {
        JsValue::Response(resp) => {
            let r = resp.borrow();
            match prop {
                "ok" => Some(JsValue::Bool(r.ok)),
                "status" => Some(JsValue::Number(r.status as f64)),
                "statusText" => Some(JsValue::Str(r.status_text.clone())),
                "url" => Some(JsValue::Str(r.url.clone())),
                "headers" => Some(JsValue::Headers(Rc::clone(&r.headers))),
                "bodyUsed" => Some(JsValue::Bool(r.body_used)),
                _ => None,
            }
        }
        _ => None,
    }
}

pub fn call_response_method(
    vm: &mut JsVm,
    receiver: &JsValue,
    method: &str,
    args: &[JsValue],
) -> Option<JsValue> {
    match receiver {
        JsValue::Response(resp) => match method {
            "text" => {
                let text = {
                    let mut r = resp.borrow_mut();
                    r.body_used = true;
                    r.body.clone()
                };
                Some(alloc_resolved_promise(vm, JsValue::Str(text)))
            }
            "json" => {
                let text = {
                    let mut r = resp.borrow_mut();
                    r.body_used = true;
                    r.body.clone()
                };
                match json_parse(&text) {
                    Ok(val) => Some(alloc_resolved_promise(vm, val)),
                    Err(err) => Some(alloc_rejected_promise(vm, JsValue::Str(err))),
                }
            }
            _ => None,
        },
        JsValue::Headers(hdrs) => {
            let name = args.first().map(JsValue::to_js_string).unwrap_or_default();
            match method {
                "get" => {
                    let found = hdrs
                        .borrow()
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case(&name))
                        .map(|(_, v)| JsValue::Str(v.clone()))
                        .unwrap_or(JsValue::Null);
                    Some(found)
                }
                "has" => Some(JsValue::Bool(
                    hdrs.borrow().iter().any(|(k, _)| k.eq_ignore_ascii_case(&name)),
                )),
                "set" => {
                    let val = args.get(1).map(JsValue::to_js_string).unwrap_or_default();
                    let mut h = hdrs.borrow_mut();
                    h.retain(|(k, _)| !k.eq_ignore_ascii_case(&name));
                    if h.len() < 64 {
                        h.push((name, val));
                    }
                    Some(JsValue::Undefined)
                }
                "append" => {
                    let val = args.get(1).map(JsValue::to_js_string).unwrap_or_default();
                    let mut h = hdrs.borrow_mut();
                    if let Some((_, existing)) = h.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(&name)) {
                        existing.push_str(", ");
                        existing.push_str(&val);
                    } else if h.len() < 64 {
                        h.push((name, val));
                    }
                    Some(JsValue::Undefined)
                }
                "delete" => {
                    hdrs.borrow_mut().retain(|(k, _)| !k.eq_ignore_ascii_case(&name));
                    Some(JsValue::Undefined)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn collect_headers_arg(val: &JsValue, out: &mut Vec<(String, String)>) {
    match val {
        JsValue::Headers(h) => {
            for (k, v) in h.borrow().iter() {
                if out.len() >= 64 {
                    break;
                }
                out.push((k.clone(), v.clone()));
            }
        }
        JsValue::Object(m) => {
            for (k, v) in m.borrow().iter() {
                if out.len() >= 64 {
                    break;
                }
                if !v.is_nullish() {
                    out.push((k.clone(), v.to_js_string()));
                }
            }
        }
        JsValue::Array(arr) => {
            for item in arr.borrow().iter() {
                if out.len() >= 64 {
                    break;
                }
                if let JsValue::Array(pair) = item {
                    let p = pair.borrow();
                    if p.len() >= 2 {
                        out.push((p[0].to_js_string(), p[1].to_js_string()));
                    }
                }
            }
        }
        _ => {}
    }
}
