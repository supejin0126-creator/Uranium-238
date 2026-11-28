use std::cell::RefCell;
use std::rc::Rc;

use super::ast::{AssignTarget, ObjPatKey};
pub use super::es6_class::{
    call_super_method, construct_class, construct_user_fn, define_class, eval_in_op,
    eval_instanceof, eval_super_call, eval_super_member, get_instance_or_class_prop,
    set_instance_or_class_prop, set_super_member,
};
use super::promise::is_callable;
use super::value::{HostContext, JsValue, MAX_JS_ARRAY_LEN};
use super::vm::JsVm;

#[inline]
pub fn is_object_like(val: &JsValue) -> bool {
    !matches!(
        val,
        JsValue::Undefined | JsValue::Null | JsValue::Bool(_) | JsValue::Number(_) | JsValue::Str(_)
    )
}

#[inline]
pub fn same_value_zero(a: &JsValue, b: &JsValue) -> bool {
    match (a, b) {
        (JsValue::Number(x), JsValue::Number(y)) => (x.is_nan() && y.is_nan()) || x == y,
        _ => a.strict_eq(b),
    }
}

pub fn set_obj_prop(vec: &mut Vec<(String, JsValue)>, key: String, val: JsValue) {
    if let Some((_, existing)) = vec.iter_mut().find(|(ek, _)| ek == &key) {
        *existing = val;
    } else {
        vec.push((key, val));
    }
}

#[inline]
fn make_pair(a: JsValue, b: JsValue) -> JsValue {
    JsValue::Array(Rc::new(RefCell::new(vec![a, b])))
}

pub fn collect_spread_items(val: &JsValue) -> Result<Vec<JsValue>, String> {
    match val {
        JsValue::Array(arr) => Ok(arr.borrow().clone()),
        JsValue::Str(s) => {
            let mut out = Vec::new();
            for c in s.chars() {
                if out.len() >= MAX_JS_ARRAY_LEN {
                    return Err(format!("RangeError: Array length exceeds limit ({MAX_JS_ARRAY_LEN})"));
                }
                out.push(JsValue::Str(c.to_string()));
            }
            Ok(out)
        }
        JsValue::Set(set) => Ok(set.borrow().clone()),
        JsValue::Map(map) => Ok(map
            .borrow()
            .iter()
            .map(|(k, v)| make_pair(k.clone(), v.clone()))
            .collect()),
        JsValue::UrlSearchParams(pairs) | JsValue::Headers(pairs) => Ok(pairs
            .borrow()
            .iter()
            .map(|(k, v)| make_pair(JsValue::Str(k.clone()), JsValue::Str(v.clone())))
            .collect()),
        _ => Err(format!("TypeError: {} is not iterable", val.typeof_str())),
    }
}

pub fn spread_into(val: &JsValue, out: &mut Vec<JsValue>) -> Result<(), String> {
    let items = collect_spread_items(val)?;
    if out.len().saturating_add(items.len()) > MAX_JS_ARRAY_LEN {
        return Err(format!("RangeError: Array length exceeds limit ({MAX_JS_ARRAY_LEN})"));
    }
    out.extend(items);
    Ok(())
}

pub fn collect_iterable_items(iter_val: &JsValue, is_in: bool) -> Vec<JsValue> {
    match (iter_val, is_in) {
        (JsValue::Array(arr), false) => arr.borrow().clone(),
        (JsValue::Array(arr), true) => (0..arr.borrow().len())
            .map(|i| JsValue::Str(i.to_string()))
            .collect(),
        (JsValue::Str(s), false) => s.chars().map(|c| JsValue::Str(c.to_string())).collect(),
        (JsValue::Str(s), true) => (0..s.chars().count())
            .map(|i| JsValue::Str(i.to_string()))
            .collect(),
        (JsValue::Object(obj), _) => obj
            .borrow()
            .iter()
            .map(|(k, v)| if is_in { JsValue::Str(k.clone()) } else { v.clone() })
            .collect(),
        (JsValue::Instance(inst), true) => inst
            .borrow()
            .fields
            .iter()
            .map(|(k, _)| JsValue::Str(k.clone()))
            .collect(),
        (JsValue::Set(set), false) => set.borrow().clone(),
        (JsValue::Map(map), false) => map
            .borrow()
            .iter()
            .map(|(k, v)| make_pair(k.clone(), v.clone()))
            .collect(),
        (JsValue::UrlSearchParams(p) | JsValue::Headers(p), false) => p
            .borrow()
            .iter()
            .map(|(k, v)| make_pair(JsValue::Str(k.clone()), JsValue::Str(v.clone())))
            .collect(),
        _ => Vec::new(),
    }
}

pub fn own_enumerable_entries(src: &JsValue) -> Vec<(String, JsValue)> {
    match src {
        JsValue::Object(obj) => obj.borrow().clone(),
        JsValue::Instance(inst) => inst.borrow().fields.clone(),
        JsValue::Array(arr) => arr
            .borrow()
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v.clone()))
            .collect(),
        JsValue::Str(s) => s
            .chars()
            .enumerate()
            .map(|(i, c)| (i.to_string(), JsValue::Str(c.to_string())))
            .collect(),
        _ => Vec::new(),
    }
}

pub fn spread_object_into(src: &JsValue, out: &mut Vec<(String, JsValue)>) {
    for (k, v) in own_enumerable_entries(src) {
        set_obj_prop(out, k, v);
    }
}

pub fn object_assign(
    vm: &mut JsVm,
    args: &[JsValue],
    host: &mut HostContext<'_>,
) -> Result<JsValue, String> {
    let Some(target) = args.first().filter(|v| !v.is_nullish()) else {
        return Err("TypeError: Cannot convert undefined or null to object".to_owned());
    };
    for src in args.iter().skip(1) {
        if src.is_nullish() {
            continue;
        }
        for (k, v) in own_enumerable_entries(src) {
            vm.set_property_or_index(target, &k, v, host)?;
        }
    }
    Ok(target.clone())
}

fn extract_entry_pair(item: &JsValue) -> Result<(JsValue, JsValue), String> {
    match item {
        JsValue::Array(pair) => {
            let p = pair.borrow();
            Ok((
                p.first().cloned().unwrap_or(JsValue::Undefined),
                p.get(1).cloned().unwrap_or(JsValue::Undefined),
            ))
        }
        JsValue::Object(obj) => {
            let o = obj.borrow();
            let k = o
                .iter()
                .find(|(ek, _)| ek == "0")
                .map(|(_, v)| v.clone())
                .unwrap_or(JsValue::Undefined);
            let v = o
                .iter()
                .find(|(ek, _)| ek == "1")
                .map(|(_, v)| v.clone())
                .unwrap_or(JsValue::Undefined);
            Ok((k, v))
        }
        _ => Err("TypeError: Iterator value is not an entry object".to_owned()),
    }
}

pub fn object_from_entries(args: &[JsValue]) -> Result<JsValue, String> {
    let Some(iter) = args.first().filter(|v| !v.is_nullish()) else {
        return Err("TypeError: Object.fromEntries requires an iterable".to_owned());
    };
    let items = collect_spread_items(iter)?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let (k, v) = extract_entry_pair(&item)?;
        set_obj_prop(&mut out, k.to_js_string(), v);
    }
    Ok(JsValue::Object(Rc::new(RefCell::new(out))))
}

pub fn object_rest(args: &[JsValue]) -> Result<JsValue, String> {
    let Some(src) = args.first().filter(|v| !v.is_nullish()) else {
        return Err("TypeError: Cannot destructure undefined or null".to_owned());
    };
    let excluded: Vec<String> = args.iter().skip(1).map(JsValue::to_js_string).collect();
    let mut out = Vec::new();
    for (k, v) in own_enumerable_entries(src) {
        if !excluded.iter().any(|ex| ex == &k) {
            set_obj_prop(&mut out, k, v);
        }
    }
    Ok(JsValue::Object(Rc::new(RefCell::new(out))))
}

fn map_set_entry(
    entries: &mut Vec<(JsValue, JsValue)>,
    key: JsValue,
    val: JsValue,
) -> Result<(), String> {
    if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| same_value_zero(k, &key)) {
        *existing = val;
        return Ok(());
    }
    if entries.len() >= MAX_JS_ARRAY_LEN {
        return Err(format!("RangeError: Map size exceeds limit ({MAX_JS_ARRAY_LEN})"));
    }
    entries.push((key, val));
    Ok(())
}

fn set_add_entry(items: &mut Vec<JsValue>, val: JsValue) -> Result<(), String> {
    if items.iter().any(|v| same_value_zero(v, &val)) {
        return Ok(());
    }
    if items.len() >= MAX_JS_ARRAY_LEN {
        return Err(format!("RangeError: Set size exceeds limit ({MAX_JS_ARRAY_LEN})"));
    }
    items.push(val);
    Ok(())
}

pub fn new_map(args: &[JsValue]) -> Result<JsValue, String> {
    let mut entries = Vec::new();
    if let Some(init) = args.first().filter(|v| !v.is_nullish()) {
        for item in collect_spread_items(init)? {
            let (k, v) = extract_entry_pair(&item)?;
            map_set_entry(&mut entries, k, v)?;
        }
    }
    Ok(JsValue::Map(Rc::new(RefCell::new(entries))))
}

pub fn new_set(args: &[JsValue]) -> Result<JsValue, String> {
    let mut items = Vec::new();
    if let Some(init) = args.first().filter(|v| !v.is_nullish()) {
        for item in collect_spread_items(init)? {
            set_add_entry(&mut items, item)?;
        }
    }
    Ok(JsValue::Set(Rc::new(RefCell::new(items))))
}

pub fn eval_collection_member(target: &JsValue, prop: &str) -> Option<JsValue> {
    match (target, prop) {
        (JsValue::Map(m), "size") => Some(JsValue::Number(m.borrow().len() as f64)),
        (JsValue::Set(s), "size") => Some(JsValue::Number(s.borrow().len() as f64)),
        _ => None,
    }
}

pub fn call_collection_method(
    vm: &mut JsVm,
    receiver: &JsValue,
    method: &str,
    args: &[JsValue],
    host: &mut HostContext<'_>,
) -> Result<Option<JsValue>, String> {
    match receiver {
        JsValue::Map(m) => {
            let key = args.first().cloned().unwrap_or(JsValue::Undefined);
            match method {
                "get" => Ok(Some(
                    m.borrow()
                        .iter()
                        .find(|(k, _)| same_value_zero(k, &key))
                        .map(|(_, v)| v.clone())
                        .unwrap_or(JsValue::Undefined),
                )),
                "set" => {
                    let val = args.get(1).cloned().unwrap_or(JsValue::Undefined);
                    map_set_entry(&mut m.borrow_mut(), key, val)?;
                    Ok(Some(JsValue::Map(Rc::clone(m))))
                }
                "has" => Ok(Some(JsValue::Bool(
                    m.borrow().iter().any(|(k, _)| same_value_zero(k, &key)),
                ))),
                "delete" => {
                    let mut list = m.borrow_mut();
                    let removed = if let Some(idx) = list.iter().position(|(k, _)| same_value_zero(k, &key)) {
                        list.remove(idx);
                        true
                    } else {
                        false
                    };
                    Ok(Some(JsValue::Bool(removed)))
                }
                "clear" => {
                    m.borrow_mut().clear();
                    Ok(Some(JsValue::Undefined))
                }
                "keys" => Ok(Some(JsValue::Array(Rc::new(RefCell::new(
                    m.borrow().iter().map(|(k, _)| k.clone()).collect(),
                ))))),
                "values" => Ok(Some(JsValue::Array(Rc::new(RefCell::new(
                    m.borrow().iter().map(|(_, v)| v.clone()).collect(),
                ))))),
                "entries" => Ok(Some(JsValue::Array(Rc::new(RefCell::new(
                    m.borrow()
                        .iter()
                        .map(|(k, v)| make_pair(k.clone(), v.clone()))
                        .collect(),
                ))))),
                "forEach" => {
                    if let Some(cb) = args.first().cloned().filter(is_callable) {
                        let this_arg = args.get(1).cloned().unwrap_or(JsValue::Undefined);
                        let snap = m.borrow().clone();
                        let map_val = JsValue::Map(Rc::clone(m));
                        for (k, v) in snap {
                            vm.invoke_callable(&cb, this_arg.clone(), &[v, k, map_val.clone()], host)?;
                        }
                    }
                    Ok(Some(JsValue::Undefined))
                }
                _ => Ok(None),
            }
        }
        JsValue::Set(s) => {
            let val = args.first().cloned().unwrap_or(JsValue::Undefined);
            match method {
                "add" => {
                    set_add_entry(&mut s.borrow_mut(), val)?;
                    Ok(Some(JsValue::Set(Rc::clone(s))))
                }
                "has" => Ok(Some(JsValue::Bool(
                    s.borrow().iter().any(|v| same_value_zero(v, &val)),
                ))),
                "delete" => {
                    let mut list = s.borrow_mut();
                    let removed = if let Some(idx) = list.iter().position(|v| same_value_zero(v, &val)) {
                        list.remove(idx);
                        true
                    } else {
                        false
                    };
                    Ok(Some(JsValue::Bool(removed)))
                }
                "clear" => {
                    s.borrow_mut().clear();
                    Ok(Some(JsValue::Undefined))
                }
                "values" | "keys" => Ok(Some(JsValue::Array(Rc::new(RefCell::new(
                    s.borrow().clone(),
                ))))),
                "entries" => Ok(Some(JsValue::Array(Rc::new(RefCell::new(
                    s.borrow()
                        .iter()
                        .map(|v| make_pair(v.clone(), v.clone()))
                        .collect(),
                ))))),
                "forEach" => {
                    if let Some(cb) = args.first().cloned().filter(is_callable) {
                        let this_arg = args.get(1).cloned().unwrap_or(JsValue::Undefined);
                        let snap = s.borrow().clone();
                        let set_val = JsValue::Set(Rc::clone(s));
                        for item in snap {
                            vm.invoke_callable(
                                &cb,
                                this_arg.clone(),
                                &[item.clone(), item, set_val.clone()],
                                host,
                            )?;
                        }
                    }
                    Ok(Some(JsValue::Undefined))
                }
                _ => Ok(None),
            }
        }
        _ => Ok(None),
    }
}

pub fn eval_destruct_assign(
    vm: &mut JsVm,
    target: &AssignTarget,
    rhs: JsValue,
    host: &mut HostContext<'_>,
) -> Result<JsValue, String> {
    assign_target_into(vm, target, rhs.clone(), host)?;
    Ok(rhs)
}

fn assign_target_into(
    vm: &mut JsVm,
    target: &AssignTarget,
    val: JsValue,
    host: &mut HostContext<'_>,
) -> Result<(), String> {
    match target {
        AssignTarget::Expr(expr) => {
            vm.write_target(expr, val, host)?;
            Ok(())
        }
        AssignTarget::Array { items, rest } => {
            let arr = collect_spread_items(&val)?;
            for (idx, entry) in items.iter().enumerate() {
                let Some((sub, def_opt)) = entry else {
                    continue;
                };
                let elem = arr.get(idx).cloned().unwrap_or(JsValue::Undefined);
                let final_v = if matches!(elem, JsValue::Undefined) {
                    match def_opt {
                        Some(d) => vm.eval_expr(d, host)?,
                        None => JsValue::Undefined,
                    }
                } else {
                    elem
                };
                assign_target_into(vm, sub, final_v, host)?;
            }
            if let Some(rest_t) = rest {
                let tail = if arr.len() > items.len() {
                    arr[items.len()..].to_vec()
                } else {
                    Vec::new()
                };
                assign_target_into(vm, rest_t, JsValue::Array(Rc::new(RefCell::new(tail))), host)?;
            }
            Ok(())
        }
        AssignTarget::Object { props, rest } => {
            if val.is_nullish() {
                return Err("TypeError: Cannot destructure undefined or null".to_owned());
            }
            let mut excluded = Vec::with_capacity(props.len());
            for (key, sub, def_opt) in props {
                let prop_name = match key {
                    ObjPatKey::Named(k) => k.clone(),
                    ObjPatKey::Computed(ke) => vm.eval_expr(ke, host)?.to_js_string(),
                };
                excluded.push(prop_name.clone());
                let raw = vm.get_property(&val, &prop_name, host)?;
                let final_v = if matches!(raw, JsValue::Undefined) {
                    match def_opt {
                        Some(d) => vm.eval_expr(d, host)?,
                        None => JsValue::Undefined,
                    }
                } else {
                    raw
                };
                assign_target_into(vm, sub, final_v, host)?;
            }
            if let Some(rest_t) = rest {
                let mut rest_obj = Vec::new();
                for (k, v) in own_enumerable_entries(&val) {
                    if !excluded.iter().any(|ex| ex == &k) {
                        set_obj_prop(&mut rest_obj, k, v);
                    }
                }
                assign_target_into(vm, rest_t, JsValue::Object(Rc::new(RefCell::new(rest_obj))), host)?;
            }
            Ok(())
        }
    }
}
