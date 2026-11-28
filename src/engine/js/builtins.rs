use std::cell::RefCell;
use std::rc::Rc;

use super::builtins_async::call_async_or_static_method;
use super::fetch_api::eval_response_member;
use super::json::{json_parse, json_stringify};
use super::promise::is_callable;
use super::regex_lit::{call_regexp_method, call_string_regex_method, eval_regexp_member, JsRegExpObj};
use super::value::{MAX_JS_ARRAY_LEN, MAX_JS_CONSOLE_LOGS, MAX_JS_STRING_BYTES};
use super::vm::{HostContext, JsEventObj, JsValue, JsVm, ListenerTarget};
use super::web_apis::{
    call_web_api_method, eval_event_new, eval_search_params_new, eval_url_new, percent_decode,
    percent_encode,
};
use crate::engine::{ConsoleEntry, ConsoleLevel};

pub fn call_builtin_global(name: &str, args: &[JsValue]) -> Result<JsValue, String> {
    let first = args.first().cloned().unwrap_or(JsValue::Undefined);
    Ok(match name {
        "parseInt" => {
            let s = first.to_js_string();
            let trimmed = s.trim();
            let radix = args
                .get(1)
                .map(|v| v.to_number() as u32)
                .filter(|&r| (2..=36).contains(&r))
                .unwrap_or_else(|| {
                    if trimmed.starts_with("0x") || trimmed.starts_with("0X") {
                        16
                    } else {
                        10
                    }
                });
            let clean = if radix == 16 {
                trimmed
                    .strip_prefix("0x")
                    .or_else(|| trimmed.strip_prefix("0X"))
                    .unwrap_or(trimmed)
            } else {
                trimmed
            };
            let mut prefix = String::new();
            for (i, ch) in clean.chars().enumerate() {
                if (i == 0 && (ch == '+' || ch == '-')) || ch.is_digit(radix) {
                    prefix.push(ch);
                } else {
                    break;
                }
            }
            match i64::from_str_radix(&prefix, radix) {
                Ok(v) => JsValue::Number(v as f64),
                Err(_) => JsValue::Number(f64::NAN),
            }
        }
        "parseFloat" => {
            let s = first.to_js_string();
            let t = s.trim();
            let mut end = 0usize;
            let mut seen_dot = false;
            for (i, ch) in t.char_indices() {
                if (i == 0 && (ch == '+' || ch == '-')) || ch.is_ascii_digit() {
                    end = i + ch.len_utf8();
                } else if ch == '.' && !seen_dot {
                    seen_dot = true;
                    end = i + ch.len_utf8();
                } else {
                    break;
                }
            }
            let n = t[..end].parse::<f64>().unwrap_or(f64::NAN);
            JsValue::Number(n)
        }
        "isNaN" => JsValue::Bool(first.to_number().is_nan()),
        "isFinite" => JsValue::Bool(first.to_number().is_finite()),
        "String" => JsValue::Str(first.to_js_string()),
        "Number" => JsValue::Number(first.to_number()),
        "Boolean" => JsValue::Bool(first.is_truthy()),
        "encodeURIComponent" => JsValue::Str(percent_encode(&first.to_js_string(), true)),
        "decodeURIComponent" => JsValue::Str(percent_decode(&first.to_js_string(), false)),
        "encodeURI" => JsValue::Str(percent_encode(&first.to_js_string(), false)),
        "decodeURI" => JsValue::Str(percent_decode(&first.to_js_string(), false)),
        "URL" => eval_url_new(args, "")?,
        "URLSearchParams" => eval_search_params_new(args),
        "Event" => eval_event_new(args, false),
        "CustomEvent" => eval_event_new(args, true),
        "RegExp" => {
            let pattern = args.first().map(JsValue::to_js_string).unwrap_or_default();
            let flags = args.get(1).map(JsValue::to_js_string).unwrap_or_default();
            JsValue::RegExp(Rc::new(RefCell::new(JsRegExpObj::new(pattern, flags))))
        }
        _ => JsValue::Undefined,
    })
}

pub fn eval_builtin_member(
    target: &JsValue,
    prop: &str,
    host: &mut HostContext<'_>,
) -> Result<Option<JsValue>, String> {
    match target {
        JsValue::RegExp(rx) => Ok(eval_regexp_member(rx, prop)),
        JsValue::Str(s) => match prop {
            "length" => Ok(Some(JsValue::Number(s.chars().count() as f64))),
            _ => Ok(None),
        },
        JsValue::Array(arr) => match prop {
            "length" => Ok(Some(JsValue::Number(arr.borrow().len() as f64))),
            _ => Ok(None),
        },
        JsValue::Math => match prop {
            "PI" => Ok(Some(JsValue::Number(std::f64::consts::PI))),
            "E" => Ok(Some(JsValue::Number(std::f64::consts::E))),
            _ => Ok(None),
        },
        JsValue::StorageRef(is_local) => {
            let map = if *is_local {
                &*host.local_storage
            } else {
                &*host.session_storage
            };
            if prop == "length" {
                return Ok(Some(JsValue::Number(map.len() as f64)));
            }
            if let Some(v) = map.get(prop) {
                return Ok(Some(JsValue::Str(v.clone())));
            }
            Ok(None)
        }
        JsValue::Event(ev) => {
            let e = ev.borrow();
            match prop {
                "type" => Ok(Some(JsValue::Str(e.event_type.clone()))),
                "target" => Ok(Some(
                    e.target.map(JsValue::Element).unwrap_or(JsValue::Null),
                )),
                "currentTarget" => Ok(Some(match e.current_target {
                    ListenerTarget::Document => JsValue::Document,
                    ListenerTarget::Window => JsValue::Window,
                    ListenerTarget::Element(id) => JsValue::Element(id),
                })),
                "defaultPrevented" => Ok(Some(JsValue::Bool(e.default_prevented))),
                _ => Ok(None),
            }
        }
        JsValue::Response(_) => Ok(eval_response_member(target, prop)),
        JsValue::Map(_) | JsValue::Set(_) => Ok(super::es6::eval_collection_member(target, prop)),
        _ => Ok(None),
    }
}

pub fn call_builtin_method(
    vm: &mut JsVm,
    receiver: &JsValue,
    method: &str,
    args: &[JsValue],
    host: &mut HostContext<'_>,
) -> Result<Option<JsValue>, String> {
    match receiver {
        JsValue::Console => {
            let level = match method {
                "log" => Some(ConsoleLevel::Log),
                "info" => Some(ConsoleLevel::Info),
                "warn" => Some(ConsoleLevel::Warn),
                "error" => Some(ConsoleLevel::Error),
                "clear" => {
                    host.console_logs.clear();
                    return Ok(Some(JsValue::Undefined));
                }
                _ => None,
            };
            if let Some(level) = level {
                let message = args
                    .iter()
                    .map(JsValue::to_js_string)
                    .collect::<Vec<_>>()
                    .join(" ");
                if host.console_logs.len() >= MAX_JS_CONSOLE_LOGS {
                    host.console_logs.remove(0);
                }
                host.console_logs.push(ConsoleEntry { level, message });
                return Ok(Some(JsValue::Undefined));
            }
            Ok(None)
        }
        JsValue::Math => {
            let a = args.first().map(JsValue::to_number).unwrap_or(f64::NAN);
            let res = match method {
                "abs" => a.abs(),
                "floor" => a.floor(),
                "ceil" => a.ceil(),
                "round" => a.round(),
                "trunc" => a.trunc(),
                "sqrt" => a.sqrt(),
                "pow" => {
                    let b = args.get(1).map(JsValue::to_number).unwrap_or(f64::NAN);
                    a.powf(b)
                }
                "min" => args
                    .iter()
                    .map(JsValue::to_number)
                    .fold(f64::INFINITY, f64::min),
                "max" => args
                    .iter()
                    .map(JsValue::to_number)
                    .fold(f64::NEG_INFINITY, f64::max),
                "random" => 0.5,
                _ => return Ok(None),
            };
            Ok(Some(JsValue::Number(res)))
        }
        JsValue::Json => match method {
            "stringify" => {
                let v = args.first().cloned().unwrap_or(JsValue::Undefined);
                Ok(Some(JsValue::Str(json_stringify(&v)?)))
            }
            "parse" => {
                let s = args.first().map(JsValue::to_js_string).unwrap_or_default();
                Ok(Some(json_parse(&s)?))
            }
            _ => Ok(None),
        },
        JsValue::StorageRef(is_local) => {
            let map = if *is_local {
                &mut *host.local_storage
            } else {
                &mut *host.session_storage
            };
            match method {
                "getItem" => {
                    let k = args.first().map(JsValue::to_js_string).unwrap_or_default();
                    Ok(Some(
                        map.get(&k)
                            .cloned()
                            .map(JsValue::Str)
                            .unwrap_or(JsValue::Null),
                    ))
                }
                "setItem" => {
                    let k = args.first().map(JsValue::to_js_string).unwrap_or_default();
                    let v = args.get(1).map(JsValue::to_js_string).unwrap_or_default();
                    if map.len() < 512 || map.contains_key(&k) {
                        map.insert(k, v);
                        *host.storage_dirty = true;
                    }
                    Ok(Some(JsValue::Undefined))
                }
                "removeItem" => {
                    let k = args.first().map(JsValue::to_js_string).unwrap_or_default();
                    if map.remove(&k).is_some() {
                        *host.storage_dirty = true;
                    }
                    Ok(Some(JsValue::Undefined))
                }
                "clear" => {
                    if !map.is_empty() {
                        map.clear();
                        *host.storage_dirty = true;
                    }
                    Ok(Some(JsValue::Undefined))
                }
                "key" => {
                    let idx = args.first().map(|v| v.to_number() as usize).unwrap_or(0);
                    let mut keys: Vec<&String> = map.keys().collect();
                    keys.sort();
                    Ok(Some(
                        keys.get(idx)
                            .map(|k| JsValue::Str((*k).clone()))
                            .unwrap_or(JsValue::Null),
                    ))
                }
                _ => Ok(None),
            }
        }
        JsValue::Event(ev) => match method {
            "preventDefault" => {
                ev.borrow_mut().default_prevented = true;
                Ok(Some(JsValue::Undefined))
            }
            "stopPropagation" => {
                ev.borrow_mut().propagation_stopped = true;
                Ok(Some(JsValue::Undefined))
            }
            _ => Ok(None),
        },
        JsValue::RegExp(rx) => Ok(call_regexp_method(rx, method, args)),
        JsValue::Str(s) => call_string_method(s, method, args),
        JsValue::Array(arr) => call_array_method(vm, Rc::clone(arr), method, args, host),
        JsValue::Map(_) | JsValue::Set(_) => {
            super::es6::call_collection_method(vm, receiver, method, args, host)
        }
        _ => {
            if let Some(v) = call_web_api_method(receiver, method, args) {
                return Ok(Some(v));
            }
            call_async_or_static_method(vm, receiver, method, args, host)
        }
    }
}

fn call_string_method(s: &str, method: &str, args: &[JsValue]) -> Result<Option<JsValue>, String> {
    if matches!(method, "match" | "search" | "replace" | "replaceAll" | "split")
        && matches!(args.first(), Some(JsValue::RegExp(_)))
    {
        return call_string_regex_method(s, method, args);
    }
    let arg0 = args.first().map(JsValue::to_js_string).unwrap_or_default();
    let res = match method {
        "match" => match s.find(&arg0) {
            Some(_) => JsValue::Array(Rc::new(RefCell::new(vec![JsValue::Str(arg0)]))),
            None => JsValue::Null,
        },
        "search" => {
            let idx = s
                .find(&arg0)
                .map(|b| s[..b].chars().count() as f64)
                .unwrap_or(-1.0);
            JsValue::Number(idx)
        }
        "trim" => JsValue::Str(s.trim().to_owned()),
        "trimStart" => JsValue::Str(s.trim_start().to_owned()),
        "trimEnd" => JsValue::Str(s.trim_end().to_owned()),
        "toLowerCase" => JsValue::Str(s.to_lowercase()),
        "toUpperCase" => JsValue::Str(s.to_uppercase()),
        "includes" => JsValue::Bool(s.contains(&arg0)),
        "startsWith" => JsValue::Bool(s.starts_with(&arg0)),
        "endsWith" => JsValue::Bool(s.ends_with(&arg0)),
        "indexOf" => {
            let idx = s
                .find(&arg0)
                .map(|b| s[..b].chars().count() as f64)
                .unwrap_or(-1.0);
            JsValue::Number(idx)
        }
        "charAt" => {
            let i = args.first().map(|v| v.to_number() as isize).unwrap_or(0);
            let ch = if i >= 0 {
                s.chars().nth(i as usize)
            } else {
                None
            };
            JsValue::Str(ch.map(|c| c.to_string()).unwrap_or_default())
        }
        "slice" | "substring" => {
            let chars: Vec<char> = s.chars().collect();
            let len = chars.len() as isize;
            let raw_start = args.first().map(|v| v.to_number() as isize).unwrap_or(0);
            let raw_end = args.get(1).map(|v| v.to_number() as isize).unwrap_or(len);
            let start = norm_index(raw_start, len);
            let end = norm_index(raw_end, len).max(start);
            JsValue::Str(chars[start..end].iter().collect())
        }
        "split" => {
            let mut parts = Vec::new();
            if arg0.is_empty() {
                for c in s.chars() {
                    if parts.len() >= MAX_JS_ARRAY_LEN {
                        return Err(format!("RangeError: Array length exceeds limit ({MAX_JS_ARRAY_LEN})"));
                    }
                    parts.push(JsValue::Str(c.to_string()));
                }
            } else {
                for p in s.split(&arg0) {
                    if parts.len() >= MAX_JS_ARRAY_LEN {
                        return Err(format!("RangeError: Array length exceeds limit ({MAX_JS_ARRAY_LEN})"));
                    }
                    parts.push(JsValue::Str(p.to_owned()));
                }
            }
            JsValue::Array(Rc::new(RefCell::new(parts)))
        }
        "replace" => {
            let rep = args.get(1).map(JsValue::to_js_string).unwrap_or_default();
            JsValue::Str(bounded_replace(s, &arg0, &rep, Some(1))?)
        }
        "replaceAll" => {
            let rep = args.get(1).map(JsValue::to_js_string).unwrap_or_default();
            JsValue::Str(bounded_replace(s, &arg0, &rep, None)?)
        }
        "repeat" => {
            let raw = args.first().map(JsValue::to_number).unwrap_or(0.0);
            if !raw.is_finite() || raw < 0.0 || raw > MAX_JS_STRING_BYTES as f64 {
                return Err(format!("RangeError: Invalid repeat count ({raw})"));
            }
            let count = raw as usize;
            if s.len().saturating_mul(count) > MAX_JS_STRING_BYTES {
                return Err(format!(
                    "RangeError: String length exceeds limit ({MAX_JS_STRING_BYTES} bytes)"
                ));
            }
            JsValue::Str(s.repeat(count))
        }
        _ => return Ok(None),
    };
    Ok(Some(res))
}

fn bounded_replace(
    s: &str,
    needle: &str,
    rep: &str,
    limit: Option<usize>,
) -> Result<String, String> {
    let mut out = String::with_capacity(s.len().min(MAX_JS_STRING_BYTES));
    let push_checked = |buf: &mut String, piece: &str| -> Result<(), String> {
        if buf.len().saturating_add(piece.len()) > MAX_JS_STRING_BYTES {
            return Err(format!(
                "RangeError: String length exceeds limit ({MAX_JS_STRING_BYTES} bytes)"
            ));
        }
        buf.push_str(piece);
        Ok(())
    };
    if needle.is_empty() {
        let mut count = 0usize;
        if limit != Some(0) {
            push_checked(&mut out, rep)?;
            count += 1;
        }
        for ch in s.chars() {
            let mut tmp = [0u8; 4];
            push_checked(&mut out, ch.encode_utf8(&mut tmp))?;
            if limit.is_none_or(|lim| count < lim) {
                push_checked(&mut out, rep)?;
                count += 1;
            }
        }
        return Ok(out);
    }
    let mut rest = s;
    let mut count = 0usize;
    while limit.is_none_or(|lim| count < lim) {
        let Some(pos) = rest.find(needle) else {
            break;
        };
        push_checked(&mut out, &rest[..pos])?;
        push_checked(&mut out, rep)?;
        rest = &rest[pos + needle.len()..];
        count += 1;
    }
    push_checked(&mut out, rest)?;
    Ok(out)
}

fn call_array_method(
    vm: &mut JsVm,
    arr: Rc<RefCell<Vec<JsValue>>>,
    method: &str,
    args: &[JsValue],
    host: &mut HostContext<'_>,
) -> Result<Option<JsValue>, String> {
    match method {
        "push" => {
            let mut a = arr.borrow_mut();
            if a.len().saturating_add(args.len()) > MAX_JS_ARRAY_LEN {
                return Err(format!("RangeError: Array length exceeds limit ({MAX_JS_ARRAY_LEN})"));
            }
            for v in args {
                a.push(v.clone());
            }
            Ok(Some(JsValue::Number(a.len() as f64)))
        }
        "pop" => Ok(Some(arr.borrow_mut().pop().unwrap_or(JsValue::Undefined))),
        "shift" => {
            let mut a = arr.borrow_mut();
            Ok(Some(if a.is_empty() {
                JsValue::Undefined
            } else {
                a.remove(0)
            }))
        }
        "unshift" => {
            let mut a = arr.borrow_mut();
            if a.len().saturating_add(args.len()) > MAX_JS_ARRAY_LEN {
                return Err(format!("RangeError: Array length exceeds limit ({MAX_JS_ARRAY_LEN})"));
            }
            for (i, v) in args.iter().enumerate() {
                a.insert(i, v.clone());
            }
            Ok(Some(JsValue::Number(a.len() as f64)))
        }
        "reverse" => {
            arr.borrow_mut().reverse();
            Ok(Some(JsValue::Array(arr)))
        }
        "join" => {
            let sep = args
                .first()
                .map(JsValue::to_js_string)
                .unwrap_or_else(|| ",".to_owned());
            let mut joined = String::new();
            for (i, v) in arr.borrow().iter().enumerate() {
                if i > 0 {
                    if joined.len().saturating_add(sep.len()) > MAX_JS_STRING_BYTES {
                        return Err(format!(
                            "RangeError: String length exceeds limit ({MAX_JS_STRING_BYTES} bytes)"
                        ));
                    }
                    joined.push_str(&sep);
                }
                if !v.is_nullish() {
                    let part = v.to_js_string();
                    if joined.len().saturating_add(part.len()) > MAX_JS_STRING_BYTES {
                        return Err(format!(
                            "RangeError: String length exceeds limit ({MAX_JS_STRING_BYTES} bytes)"
                        ));
                    }
                    joined.push_str(&part);
                }
            }
            Ok(Some(JsValue::Str(joined)))
        }
        "includes" => {
            let needle = args.first().cloned().unwrap_or(JsValue::Undefined);
            let found = arr.borrow().iter().any(|v| v.strict_eq(&needle));
            Ok(Some(JsValue::Bool(found)))
        }
        "indexOf" => {
            let needle = args.first().cloned().unwrap_or(JsValue::Undefined);
            let idx = arr
                .borrow()
                .iter()
                .position(|v| v.strict_eq(&needle))
                .map(|i| i as f64)
                .unwrap_or(-1.0);
            Ok(Some(JsValue::Number(idx)))
        }
        "slice" => {
            let a = arr.borrow();
            let len = a.len() as isize;
            let s = norm_index(args.first().map(|v| v.to_number() as isize).unwrap_or(0), len);
            let e = norm_index(args.get(1).map(|v| v.to_number() as isize).unwrap_or(len), len).max(s);
            Ok(Some(JsValue::Array(Rc::new(RefCell::new(a[s..e].to_vec())))))
        }
        "splice" => {
            let mut a = arr.borrow_mut();
            let len = a.len() as isize;
            let start = norm_index(args.first().map(|v| v.to_number() as isize).unwrap_or(0), len);
            let del = args
                .get(1)
                .map(|v| v.to_number().max(0.0) as usize)
                .unwrap_or(a.len().saturating_sub(start))
                .min(a.len().saturating_sub(start));
            let insert_count = args.len().saturating_sub(2);
            if a.len() - del + insert_count > MAX_JS_ARRAY_LEN {
                return Err(format!("RangeError: Array length exceeds limit ({MAX_JS_ARRAY_LEN})"));
            }
            let iter_insert = args.iter().skip(2).cloned();
            let removed: Vec<JsValue> = a.splice(start..start + del, iter_insert).collect();
            Ok(Some(JsValue::Array(Rc::new(RefCell::new(removed)))))
        }
        "forEach" | "map" | "filter" | "find" | "some" | "every" => {
            let Some(cb) = args.first().cloned().filter(is_callable) else {
                return Ok(Some(JsValue::Undefined));
            };
            let snapshot = arr.borrow().clone();
            let arr_val = JsValue::Array(Rc::clone(&arr));
            let mut mapped = Vec::new();
            for (i, item) in snapshot.into_iter().enumerate() {
                let r = vm.invoke_callable(
                    &cb,
                    JsValue::Undefined,
                    &[item.clone(), JsValue::Number(i as f64), arr_val.clone()],
                    host,
                )?;
                match method {
                    "map" => mapped.push(r),
                    "filter" if r.is_truthy() => mapped.push(item),
                    "find" if r.is_truthy() => return Ok(Some(item)),
                    "some" if r.is_truthy() => return Ok(Some(JsValue::Bool(true))),
                    "every" if !r.is_truthy() => return Ok(Some(JsValue::Bool(false))),
                    _ => {}
                }
            }
            Ok(Some(match method {
                "map" | "filter" => JsValue::Array(Rc::new(RefCell::new(mapped))),
                "find" | "forEach" => JsValue::Undefined,
                "some" => JsValue::Bool(false),
                "every" => JsValue::Bool(true),
                _ => JsValue::Undefined,
            }))
        }
        _ => Ok(None),
    }
}

#[inline]
fn norm_index(idx: isize, len: isize) -> usize {
    if idx < 0 {
        (len + idx).max(0) as usize
    } else {
        idx.min(len) as usize
    }
}

pub fn make_event_value(
    event_type: &str,
    target: Option< crate::engine::arena::NodeId>,
    current_target: ListenerTarget,
) -> (Rc<RefCell<JsEventObj>>, JsValue) {
    let rc = Rc::new(RefCell::new(JsEventObj {
        event_type: event_type.to_owned(),
        target,
        current_target,
        default_prevented: false,
        propagation_stopped: false,
    }));
    let val = JsValue::Event(Rc::clone(&rc));
    (rc, val)
}
