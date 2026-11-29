use std::cell::RefCell;
use std::rc::Rc;

use super::builtins::call_builtin_global;
use super::dom_viewport::{call_window_method, filter_callable_arg};
use super::es6;
use super::fetch_api::{call_response_method, eval_fetch_call};
use super::promise::{call_promise_method, call_promise_static, is_callable};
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
        "__uranium_noop" => "__uranium_noop",
        "__uranium_obj_rest" => "__uranium_obj_rest",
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
        "__uranium_noop" => Ok(JsValue::Undefined),
        "__uranium_obj_rest" => es6::object_rest(args),
        other => call_builtin_global(other, args),
    }
}

pub fn call_async_or_static_method(
    vm: &mut JsVm,
    receiver: &JsValue,
    method: &str,
    args: &[JsValue],
    host: &mut HostContext<'_>,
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
            "from" => {
                let mut items = match args.first() {
                    Some(v) => es6::collect_spread_items(v).unwrap_or_default(),
                    None => Vec::new(),
                };
                if let Some(map_fn) = args.get(1).cloned().filter(is_callable) {
                    let this_arg = args.get(2).cloned().unwrap_or(JsValue::Undefined);
                    for (i, item) in items.iter_mut().enumerate() {
                        *item = vm.invoke_callable(
                            &map_fn,
                            this_arg.clone(),
                            &[item.clone(), JsValue::Number(i as f64)],
                            host,
                        )?;
                    }
                }
                Ok(Some(JsValue::Array(Rc::new(RefCell::new(items)))))
            }
            _ => Ok(None),
        },
        JsValue::ObjectNamespace => match method {
            "keys" | "values" | "entries" => {
                let pairs = args
                    .first()
                    .filter(|v| matches!(v, JsValue::Object(_) | JsValue::Instance(_)))
                    .map(es6::own_enumerable_entries)
                    .unwrap_or_default();
                let list = pairs
                    .into_iter()
                    .map(|(k, v)| match method {
                        "keys" => JsValue::Str(k),
                        "values" => v,
                        _ => JsValue::Array(Rc::new(RefCell::new(vec![JsValue::Str(k), v]))),
                    })
                    .collect();
                Ok(Some(JsValue::Array(Rc::new(RefCell::new(list)))))
            }
            "assign" => Ok(Some(es6::object_assign(vm, args, host)?)),
            "fromEntries" => Ok(Some(es6::object_from_entries(args)?)),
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
