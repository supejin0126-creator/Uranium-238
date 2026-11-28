use std::cell::RefCell;
use std::rc::Rc;

use super::builtins::call_builtin_global;
use super::dom_viewport::{call_window_method, filter_callable_arg};
use super::fetch_api::{call_response_method, eval_fetch_call};
use super::promise::{call_promise_method, call_promise_static};
use super::value::JsValue;
use super::vm::{HostContext, JsVm};
use super::web_apis::eval_url_new;

pub fn global_fn_token(name: &str) -> Option<&'static str> {
    Some(match name {
        "parseInt" => "parseInt",
        "parseFloat" => "parseFloat",
        "isNaN" => "isNaN",
        "isFinite" => "isFinite",
        "String" => "String",
        "Number" => "Number",
        "Boolean" => "Boolean",
        "encodeURIComponent" => "encodeURIComponent",
        "decodeURIComponent" => "decodeURIComponent",
        "encodeURI" => "encodeURI",
        "decodeURI" => "decodeURI",
        "URL" => "URL",
        "URLSearchParams" => "URLSearchParams",
        "RegExp" => "RegExp",
        "Event" => "Event",
        "CustomEvent" => "CustomEvent",
        "matchMedia" => "matchMedia",
        "__twfwb_noop" => "__twfwb_noop",
        "setTimeout" => "setTimeout",
        "clearTimeout" => "clearTimeout",
        "setInterval" => "setInterval",
        "clearInterval" => "clearInterval",
        "requestAnimationFrame" => "requestAnimationFrame",
        "cancelAnimationFrame" => "cancelAnimationFrame",
        "queueMicrotask" => "queueMicrotask",
        "fetch" => "fetch",
        "scrollTo" => "scrollTo",
        "scroll" => "scroll",
        "scrollBy" => "scrollBy",
        _ => return None,
    })
}

pub fn call_builtin_global_with_vm(
    vm: &mut JsVm,
    name: &str,
    args: &[JsValue],
    host: &mut HostContext<'_>,
) -> Result<JsValue, String> {
    match name {
        "setTimeout" | "setInterval" => {
            let Some(cb) = filter_callable_arg(args.first()) else {
                return Ok(JsValue::Number(0.0));
            };
            let delay = args.get(1).map(JsValue::to_number).unwrap_or(0.0);
            let extra = if args.len() > 2 { args[2..].to_vec() } else { Vec::new() };
            let id = vm.scheduler.set_timer(cb, delay, extra, name == "setInterval");
            Ok(JsValue::Number(id as f64))
        }
        "clearTimeout" | "clearInterval" => {
            let id = args.first().map(JsValue::to_number).unwrap_or(0.0);
            if id.is_finite() && id > 0.0 {
                vm.scheduler.clear_timer(id as u64);
            }
            Ok(JsValue::Undefined)
        }
        "requestAnimationFrame" => {
            let Some(cb) = filter_callable_arg(args.first()) else {
                return Ok(JsValue::Number(0.0));
            };
            Ok(JsValue::Number(vm.scheduler.request_animation_frame(cb) as f64))
        }
        "cancelAnimationFrame" => {
            let id = args.first().map(JsValue::to_number).unwrap_or(0.0);
            if id.is_finite() && id > 0.0 {
                vm.scheduler.cancel_animation_frame(id as u64);
            }
            Ok(JsValue::Undefined)
        }
        "queueMicrotask" => {
            if let Some(cb) = filter_callable_arg(args.first()) {
                vm.enqueue_microtask(cb, Vec::new());
            }
            Ok(JsValue::Undefined)
        }
        "fetch" => Ok(eval_fetch_call(vm, args)),
        "scrollTo" | "scroll" | "scrollBy" | "matchMedia" => {
            Ok(call_window_method(vm, name, args, host)?.unwrap_or(JsValue::Undefined))
        }
        "URL" => eval_url_new(args, host.document_url),
        "__twfwb_noop" => Ok(JsValue::Undefined),
        other => call_builtin_global(other, args),
    }
}

pub fn call_async_or_static_method(
    vm: &mut JsVm,
    receiver: &JsValue,
    method: &str,
    args: &[JsValue],
) -> Result<Option<JsValue>, String> {
    match receiver {
        JsValue::Performance if method == "now" => {
            Ok(Some(JsValue::Number(vm.scheduler.performance_now_ms())))
        }
        JsValue::Date if method == "now" => {
            Ok(Some(JsValue::Number(vm.scheduler.date_now_ms())))
        }
        JsValue::Promise(pid) => Ok(call_promise_method(vm, *pid, method, args)),
        JsValue::PromiseNamespace => Ok(call_promise_static(vm, method, args)),
        JsValue::Response(_) | JsValue::Headers(_) => {
            Ok(call_response_method(vm, receiver, method, args))
        }
        JsValue::ArrayNamespace => match method {
            "isArray" => Ok(Some(JsValue::Bool(
                args.first().is_some_and(|v| matches!(v, JsValue::Array(_))),
            ))),
            "from" => Ok(Some(match args.first() {
                Some(JsValue::Array(a)) => JsValue::Array(Rc::new(RefCell::new(a.borrow().clone()))),
                Some(JsValue::Str(s)) => JsValue::Array(Rc::new(RefCell::new(
                    s.chars().map(|c| JsValue::Str(c.to_string())).collect(),
                ))),
                _ => JsValue::Array(Rc::new(RefCell::new(Vec::new()))),
            })),
            _ => Ok(None),
        },
        JsValue::ObjectNamespace => match (method, args.first()) {
            ("keys", Some(JsValue::Object(obj))) => Ok(Some(JsValue::Array(Rc::new(RefCell::new(
                obj.borrow().iter().map(|(k, _)| JsValue::Str(k.clone())).collect(),
            ))))),
            ("values", Some(JsValue::Object(obj))) => Ok(Some(JsValue::Array(Rc::new(RefCell::new(
                obj.borrow().iter().map(|(_, v)| v.clone()).collect(),
            ))))),
            ("entries", Some(JsValue::Object(obj))) => Ok(Some(JsValue::Array(Rc::new(RefCell::new(
                obj.borrow()
                    .iter()
                    .map(|(k, v)| JsValue::Array(Rc::new(RefCell::new(vec![JsValue::Str(k.clone()), v.clone()]))))
                    .collect(),
            ))))),
            ("keys" | "values" | "entries", _) => {
                Ok(Some(JsValue::Array(Rc::new(RefCell::new(Vec::new())))))
            }
            _ => Ok(None),
        },
        JsValue::Number(n) => match method {
            "toFixed" => {
                let d = args.first().map(JsValue::to_number).unwrap_or(0.0);
                let digits = if d.is_finite() { d.clamp(0.0, 20.0) as usize } else { 0 };
                Ok(Some(JsValue::Str(format!("{:.digits$}", n))))
            }
            "toString" => Ok(Some(JsValue::Str(receiver.to_js_string()))),
            _ => Ok(None),
        },
        _ => Ok(None),
    }
}
