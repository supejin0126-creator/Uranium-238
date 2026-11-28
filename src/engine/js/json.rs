use std::cell::RefCell;
use std::rc::Rc;

use super::ast::{Expr, ObjectProp, UnaryOp};
use super::value::{JsValue, MAX_JS_CALL_DEPTH, MAX_JS_STRING_BYTES};

pub fn json_stringify(val: &JsValue) -> Result<String, String> {
    let mut out = String::new();
    let mut seen = Vec::new();
    json_stringify_into(val, &mut out, &mut seen, 0)?;
    Ok(out)
}

fn json_push_str(out: &mut String, s: &str) -> Result<(), String> {
    if out.len().saturating_add(s.len()) > MAX_JS_STRING_BYTES {
        return Err(format!(
            "RangeError: JSON output exceeds limit ({MAX_JS_STRING_BYTES} bytes)"
        ));
    }
    out.push_str(s);
    Ok(())
}

fn json_stringify_into(
    val: &JsValue,
    out: &mut String,
    seen: &mut Vec<usize>,
    depth: usize,
) -> Result<(), String> {
    if depth > MAX_JS_CALL_DEPTH {
        return Err(format!(
            "RangeError: JSON.stringify recursion limit ({MAX_JS_CALL_DEPTH}) exceeded"
        ));
    }
    match val {
        JsValue::Null
        | JsValue::Undefined
        | JsValue::Function(_)
        | JsValue::Class(_)
        | JsValue::GlobalFn(_) => json_push_str(out, "null"),
        JsValue::Bool(b) => json_push_str(out, if *b { "true" } else { "false" }),
        JsValue::Number(n) => {
            if n.is_finite() {
                json_push_str(out, &val.to_js_string())
            } else {
                json_push_str(out, "null")
            }
        }
        JsValue::Str(s) => {
            json_push_str(out, "\"")?;
            for ch in s.chars() {
                match ch {
                    '"' => json_push_str(out, "\\\"")?,
                    '\\' => json_push_str(out, "\\\\")?,
                    '\n' => json_push_str(out, "\\n")?,
                    '\r' => json_push_str(out, "\\r")?,
                    '\t' => json_push_str(out, "\\t")?,
                    c => {
                        let mut buf = [0u8; 4];
                        json_push_str(out, c.encode_utf8(&mut buf))?;
                    }
                }
            }
            json_push_str(out, "\"")
        }
        JsValue::Array(arr) => {
            let ptr = Rc::as_ptr(arr) as usize;
            if seen.contains(&ptr) {
                return Err("TypeError: Converting circular structure to JSON".to_owned());
            }
            seen.push(ptr);
            json_push_str(out, "[")?;
            let items = arr.borrow().clone();
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    json_push_str(out, ",")?;
                }
                json_stringify_into(item, out, seen, depth + 1)?;
            }
            json_push_str(out, "]")?;
            seen.pop();
            Ok(())
        }
        JsValue::Object(obj) => {
            let ptr = Rc::as_ptr(obj) as usize;
            let props = obj.borrow().clone();
            stringify_kv_pairs(ptr, props, out, seen, depth)
        }
        JsValue::Instance(inst) => {
            let ptr = Rc::as_ptr(inst) as usize;
            let props = inst.borrow().fields.clone();
            stringify_kv_pairs(ptr, props, out, seen, depth)
        }
        _ => json_push_str(out, "{}"),
    }
}

fn stringify_kv_pairs(
    ptr: usize,
    props: Vec<(String, JsValue)>,
    out: &mut String,
    seen: &mut Vec<usize>,
    depth: usize,
) -> Result<(), String> {
    if seen.contains(&ptr) {
        return Err("TypeError: Converting circular structure to JSON".to_owned());
    }
    seen.push(ptr);
    json_push_str(out, "{")?;
    let mut first = true;
    for (k, v) in props {
        if matches!(
            v,
            JsValue::Undefined | JsValue::Function(_) | JsValue::Class(_)
        ) {
            continue;
        }
        if !first {
            json_push_str(out, ",")?;
        }
        first = false;
        json_stringify_into(&JsValue::Str(k), out, seen, depth + 1)?;
        json_push_str(out, ":")?;
        json_stringify_into(&v, out, seen, depth + 1)?;
    }
    json_push_str(out, "}")?;
    seen.pop();
    Ok(())
}

pub fn json_parse(src: &str) -> Result<JsValue, String> {
    let trimmed = src.trim();
    if trimmed.is_empty() {
        return Err("SyntaxError: Unexpected end of JSON input".to_owned());
    }
    let expr = super::parser::parse_expression_str(trimmed)
        .map_err(|e| format!("SyntaxError: JSON.parse failed: {e}"))?;
    eval_json_expr(&expr, 0)
}

fn eval_json_expr(expr: &Expr, depth: usize) -> Result<JsValue, String> {
    if depth > MAX_JS_CALL_DEPTH {
        return Err(format!(
            "RangeError: JSON.parse nesting limit ({MAX_JS_CALL_DEPTH}) exceeded"
        ));
    }
    match expr {
        Expr::Null => Ok(JsValue::Null),
        Expr::Bool(b) => Ok(JsValue::Bool(*b)),
        Expr::Number(n) => Ok(JsValue::Number(*n)),
        Expr::Unary {
            op: UnaryOp::Neg,
            expr: inner,
        } => {
            if let Expr::Number(n) = inner.as_ref() {
                Ok(JsValue::Number(-*n))
            } else {
                Err("SyntaxError: Invalid JSON number".to_owned())
            }
        }
        Expr::Str(s) => Ok(JsValue::Str(s.clone())),
        Expr::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for it in items {
                out.push(eval_json_expr(it, depth + 1)?);
            }
            Ok(JsValue::Array(Rc::new(RefCell::new(out))))
        }
        Expr::Object(props) => {
            let mut out = Vec::with_capacity(props.len());
            for prop in props {
                match prop {
                    ObjectProp::KeyVal(k, v) => out.push((k.clone(), eval_json_expr(v, depth + 1)?)),
                    _ => return Err("SyntaxError: Invalid JSON value".to_owned()),
                }
            }
            Ok(JsValue::Object(Rc::new(RefCell::new(out))))
        }
        _ => Err("SyntaxError: Invalid JSON value".to_owned()),
    }
}
