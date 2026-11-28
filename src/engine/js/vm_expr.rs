use std::cell::RefCell;
use std::rc::Rc;

use super::ast::{AssignOp, BinOp, Expr, ObjectProp, TemplateExprPart, UnaryOp, UpdateOp};
use super::builtins::{call_builtin_method, eval_builtin_member};
use super::dom_bindings::{call_dom_method, eval_dom_member, set_dom_member};
use super::es6;
use super::fetch_api::new_headers_value;
use super::promise::new_promise;
use super::regex_lit::JsRegExpObj;
use super::value::{
    eval_binary_eager, js_to_i32, HostContext, JsValue, MAX_JS_ARRAY_LEN, MAX_JS_STRING_BYTES,
};
use super::vm::JsVm;
use super::web_apis::{eval_event_new, eval_search_params_new, eval_url_new, eval_web_api_member};

impl JsVm {
    pub fn eval_expr(&mut self, expr: &Expr, host: &mut HostContext<'_>) -> Result<JsValue, String> {
        self.tick()?;
        match expr {
            Expr::Number(n) => Ok(JsValue::Number(*n)),
            Expr::Str(s) => Ok(JsValue::Str(s.clone())),
            Expr::Regex { pattern, flags } => Ok(JsValue::RegExp(Rc::new(RefCell::new(
                JsRegExpObj::new(pattern.clone(), flags.clone()),
            )))),
            Expr::Bool(b) => Ok(JsValue::Bool(*b)),
            Expr::Null => Ok(JsValue::Null),
            Expr::Undefined => Ok(JsValue::Undefined),
            Expr::This => Ok(self.this_stack.last().cloned().unwrap_or(JsValue::Window)),
            Expr::Ident(name) => Ok(self.lookup_var(name).unwrap_or(JsValue::Undefined)),
            Expr::Template(parts) => {
                let mut out = String::new();
                for p in parts {
                    match p {
                        TemplateExprPart::Lit(s) => out.push_str(s),
                        TemplateExprPart::Expr(e) => {
                            out.push_str(&self.eval_expr(e, host)?.to_js_string());
                        }
                    }
                    if out.len() > MAX_JS_STRING_BYTES {
                        return Err("RangeError: Maximum JS string length exceeded".to_owned());
                    }
                }
                Ok(JsValue::Str(out))
            }
            Expr::Array(items) => {
                let mut vec = Vec::with_capacity(items.len());
                for it in items {
                    if let Expr::Spread(inner) = it {
                        let sv = self.eval_expr(inner, host)?;
                        es6::spread_into(&sv, &mut vec)?;
                    } else {
                        if vec.len() >= MAX_JS_ARRAY_LEN {
                            return Err(format!("RangeError: Array length exceeds limit ({MAX_JS_ARRAY_LEN})"));
                        }
                        vec.push(self.eval_expr(it, host)?);
                    }
                }
                Ok(JsValue::Array(Rc::new(RefCell::new(vec))))
            }
            Expr::Object(props) => {
                let mut vec: Vec<(String, JsValue)> = Vec::with_capacity(props.len());
                for prop in props {
                    match prop {
                        ObjectProp::KeyVal(k, v_expr) => {
                            let v = self.eval_expr(v_expr, host)?;
                            es6::set_obj_prop(&mut vec, k.clone(), v);
                        }
                        ObjectProp::Computed(k_expr, v_expr) => {
                            let k = self.eval_expr(k_expr, host)?.to_js_string();
                            let v = self.eval_expr(v_expr, host)?;
                            es6::set_obj_prop(&mut vec, k, v);
                        }
                        ObjectProp::Spread(s_expr) => {
                            let src = self.eval_expr(s_expr, host)?;
                            es6::spread_object_into(&src, &mut vec);
                        }
                    }
                }
                Ok(JsValue::Object(Rc::new(RefCell::new(vec))))
            }
            Expr::Spread(_) => Err("SyntaxError: Unexpected spread syntax".to_owned()),
            Expr::Func {
                name,
                params,
                rest_param,
                body,
                is_async,
                is_arrow,
            } => {
                let super_cls = if *is_arrow {
                    self.super_class_stack.last().copied().flatten()
                } else {
                    None
                };
                let bound_this = if *is_arrow {
                    Some(self.this_stack.last().cloned().unwrap_or(JsValue::Window))
                } else {
                    None
                };
                let fid = self.alloc_func_full(
                    params.clone(),
                    rest_param.clone(),
                    body.clone(),
                    *is_async,
                    super_cls,
                    bound_this,
                );
                if let Some(n) = name {
                    self.define_var(n.clone(), JsValue::Function(fid));
                }
                Ok(JsValue::Function(fid))
            }
            Expr::Class(def) => es6::define_class(self, def, false, host),
            Expr::SuperCall(arg_exprs) => {
                let args = self.eval_args(arg_exprs, host)?;
                es6::eval_super_call(self, &args, host)
            }
            Expr::SuperMember(prop) => es6::eval_super_member(self, prop, host),
            Expr::DestructAssign { target, value } => {
                let rhs = self.eval_expr(value, host)?;
                es6::eval_destruct_assign(self, target, rhs, host)
            }
            Expr::Await(_) => Err("SyntaxError: await is only valid inside async functions".to_owned()),
            Expr::Member { obj, prop, optional } => {
                let target = self.eval_expr(obj, host)?;
                if *optional && target.is_nullish() {
                    return Ok(JsValue::Undefined);
                }
                self.get_property(&target, prop, host)
            }
            Expr::Index {
                obj,
                index,
                optional,
            } => {
                let target = self.eval_expr(obj, host)?;
                if *optional && target.is_nullish() {
                    return Ok(JsValue::Undefined);
                }
                let key = self.eval_expr(index, host)?;
                self.get_index(&target, &key, host)
            }
            Expr::Call { callee, args } => self.eval_call(callee, args, host),
            Expr::New { callee, args } => self.eval_new(callee, args, host),
            Expr::Unary { op, expr } => {
                if *op == UnaryOp::Typeof {
                    if let Expr::Ident(name) = expr.as_ref() {
                        let v = self.lookup_var(name).unwrap_or(JsValue::Undefined);
                        return Ok(JsValue::Str(v.typeof_str().to_owned()));
                    }
                }
                let v = self.eval_expr(expr, host)?;
                Ok(match op {
                    UnaryOp::Neg => JsValue::Number(-v.to_number()),
                    UnaryOp::Pos => JsValue::Number(v.to_number()),
                    UnaryOp::Not => JsValue::Bool(!v.is_truthy()),
                    UnaryOp::BitNot => JsValue::Number(!js_to_i32(v.to_number()) as f64),
                    UnaryOp::Typeof => JsValue::Str(v.typeof_str().to_owned()),
                    UnaryOp::Void => JsValue::Undefined,
                })
            }
            Expr::Update { op, target, prefix } => self.eval_update(*op, target, *prefix, host),
            Expr::Binary { op, left, right } => self.eval_binary(*op, left, right, host),
            Expr::Assign { op, target, value } => self.eval_assign(*op, target, value, host),
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                if self.eval_expr(cond, host)?.is_truthy() {
                    self.eval_expr(then_expr, host)
                } else {
                    self.eval_expr(else_expr, host)
                }
            }
        }
    }

    pub fn get_property(
        &mut self,
        target: &JsValue,
        prop: &str,
        host: &mut HostContext<'_>,
    ) -> Result<JsValue, String> {
        if let Some(v) = eval_dom_member(self, target, prop, host)? {
            return Ok(v);
        }
        if let Some(v) = eval_builtin_member(target, prop, host)? {
            return Ok(v);
        }
        if let Some(v) = eval_web_api_member(target, prop, host) {
            return Ok(v);
        }
        if let Some(v) = es6::get_instance_or_class_prop(self, target, prop, host)? {
            return Ok(v);
        }
        if let JsValue::Object(map) = target {
            if let Some((_, v)) = map.borrow().iter().find(|(k, _)| k == prop) {
                return Ok(v.clone());
            }
        }
        Ok(JsValue::Undefined)
    }

    fn get_index(
        &mut self,
        target: &JsValue,
        key: &JsValue,
        host: &mut HostContext<'_>,
    ) -> Result<JsValue, String> {
        let idx = key.to_number();
        if idx >= 0.0 && idx.fract() == 0.0 {
            match target {
                JsValue::Array(arr) => {
                    return Ok(arr.borrow().get(idx as usize).cloned().unwrap_or(JsValue::Undefined))
                }
                JsValue::Str(s) => {
                    return Ok(s
                        .chars()
                        .nth(idx as usize)
                        .map(|c| JsValue::Str(c.to_string()))
                        .unwrap_or(JsValue::Undefined))
                }
                _ => {}
            }
        }
        self.get_property(target, &key.to_js_string(), host)
    }

    pub(super) fn set_property_or_index(
        &mut self,
        target: &JsValue,
        prop: &str,
        val: JsValue,
        host: &mut HostContext<'_>,
    ) -> Result<JsValue, String> {
        if set_dom_member(self, target, prop, val.clone(), host)? {
            return Ok(val);
        }
        if es6::set_instance_or_class_prop(self, target, prop, val.clone(), host)? {
            return Ok(val);
        }
        match target {
            JsValue::Object(map) => {
                let mut m = map.borrow_mut();
                if let Some((_, existing)) = m.iter_mut().find(|(k, _)| k == prop) {
                    *existing = val.clone();
                } else {
                    m.push((prop.to_owned(), val.clone()));
                }
            }
            JsValue::Array(arr) => {
                if prop == "length" {
                    let n = val.to_number();
                    if !n.is_finite() || n < 0.0 || n > MAX_JS_ARRAY_LEN as f64 {
                        return Err(format!("RangeError: Invalid array length ({n})"));
                    }
                    arr.borrow_mut().resize(n as usize, JsValue::Undefined);
                } else if let Ok(idx) = prop.parse::<usize>() {
                    if idx >= MAX_JS_ARRAY_LEN {
                        return Err(format!("RangeError: Array index exceeds limit ({MAX_JS_ARRAY_LEN})"));
                    }
                    let mut a = arr.borrow_mut();
                    if idx >= a.len() {
                        a.resize(idx + 1, JsValue::Undefined);
                    }
                    a[idx] = val.clone();
                }
            }
            JsValue::StorageRef(is_local) => {
                let s = val.to_js_string();
                let map = if *is_local {
                    &mut *host.local_storage
                } else {
                    &mut *host.session_storage
                };
                if map.len() < 512 || map.contains_key(prop) {
                    map.insert(prop.to_owned(), s);
                    *host.storage_dirty = true;
                }
            }
            _ => {}
        }
        Ok(val)
    }

    fn eval_args(
        &mut self,
        arg_exprs: &[Expr],
        host: &mut HostContext<'_>,
    ) -> Result<Vec<JsValue>, String> {
        let mut args = Vec::with_capacity(arg_exprs.len());
        for a in arg_exprs {
            if let Expr::Spread(inner) = a {
                let sv = self.eval_expr(inner, host)?;
                es6::spread_into(&sv, &mut args)?;
            } else {
                args.push(self.eval_expr(a, host)?);
            }
        }
        Ok(args)
    }

    fn eval_new(
        &mut self,
        callee: &Expr,
        arg_exprs: &[Expr],
        host: &mut HostContext<'_>,
    ) -> Result<JsValue, String> {
        let args = self.eval_args(arg_exprs, host)?;
        let ctor_name = match callee {
            Expr::Ident(n) => Some(n.as_str()),
            Expr::Member { prop, .. } => Some(prop.as_str()),
            _ => None,
        };
        let c = self.eval_expr(callee, host)?;
        match &c {
            JsValue::Class(cid) => es6::construct_class(self, *cid, &args, host),
            JsValue::Function(fid) => es6::construct_user_fn(self, *fid, &args, host),
            JsValue::MapNamespace => es6::new_map(&args),
            JsValue::SetNamespace => es6::new_set(&args),
            JsValue::PromiseNamespace => Ok(new_promise(self, &args, host)),
            JsValue::ArrayNamespace => {
                let items = if args.len() == 1 {
                    if let JsValue::Number(n) = args[0] {
                        if !n.is_finite() || n < 0.0 || n.fract() != 0.0 || n > MAX_JS_ARRAY_LEN as f64 {
                            return Err(format!("RangeError: Invalid array length ({n})"));
                        }
                        vec![JsValue::Undefined; n as usize]
                    } else {
                        args
                    }
                } else {
                    args
                };
                Ok(JsValue::Array(Rc::new(RefCell::new(items))))
            }
            JsValue::ObjectNamespace => Ok(JsValue::Object(Rc::new(RefCell::new(Vec::new())))),
            JsValue::GlobalFn("URL") => eval_url_new(&args, host.document_url),
            JsValue::GlobalFn("URLSearchParams") => Ok(eval_search_params_new(&args)),
            JsValue::GlobalFn("Event") => Ok(eval_event_new(&args, false)),
            JsValue::GlobalFn("CustomEvent") => Ok(eval_event_new(&args, true)),
            JsValue::GlobalFn("RegExp") => {
                let pat = args.first().map(JsValue::to_js_string).unwrap_or_default();
                let flags = args.get(1).map(JsValue::to_js_string).unwrap_or_default();
                Ok(JsValue::RegExp(Rc::new(RefCell::new(JsRegExpObj::new(pat, flags)))))
            }
            JsValue::Undefined => match ctor_name {
                Some("Headers") => Ok(new_headers_value(&args)),
                Some(err @ ("Error" | "TypeError" | "RangeError" | "SyntaxError")) => {
                    let msg = args.first().map(JsValue::to_js_string).unwrap_or_default();
                    Ok(JsValue::Object(Rc::new(RefCell::new(vec![
                        ("name".to_owned(), JsValue::Str(err.to_owned())),
                        ("message".to_owned(), JsValue::Str(msg)),
                    ]))))
                }
                _ => Err("TypeError: Constructor is not a function".to_owned()),
            },
            _ => self.invoke_callable(&c, JsValue::Undefined, &args, host),
        }
    }

    fn eval_call(
        &mut self,
        callee: &Expr,
        arg_exprs: &[Expr],
        host: &mut HostContext<'_>,
    ) -> Result<JsValue, String> {
        if let Expr::SuperMember(prop) = callee {
            let args = self.eval_args(arg_exprs, host)?;
            return es6::call_super_method(self, prop, &args, host);
        }
        if let Expr::Member {
            obj,
            prop,
            optional,
        } = callee
        {
            let receiver = self.eval_expr(obj, host)?;
            if *optional && receiver.is_nullish() {
                return Ok(JsValue::Undefined);
            }
            let args = self.eval_args(arg_exprs, host)?;
            if let Some(res) = call_dom_method(self, &receiver, prop, &args, host)? {
                return Ok(res);
            }
            if let Some(res) = call_builtin_method(self, &receiver, prop, &args, host)? {
                return Ok(res);
            }
            let prop_val = self.get_property(&receiver, prop, host)?;
            return self.invoke_callable(&prop_val, receiver, &args, host);
        }
        let args = self.eval_args(arg_exprs, host)?;
        let c = self.eval_expr(callee, host)?;
        self.invoke_callable(&c, JsValue::Document, &args, host)
    }

    fn eval_update(
        &mut self,
        op: UpdateOp,
        target: &Expr,
        prefix: bool,
        host: &mut HostContext<'_>,
    ) -> Result<JsValue, String> {
        let old_num = self.eval_expr(target, host)?.to_number();
        let new_num = match op {
            UpdateOp::Inc => old_num + 1.0,
            UpdateOp::Dec => old_num - 1.0,
        };
        self.write_target(target, JsValue::Number(new_num), host)?;
        Ok(JsValue::Number(if prefix { new_num } else { old_num }))
    }

    fn eval_assign(
        &mut self,
        op: AssignOp,
        target: &Expr,
        value: &Expr,
        host: &mut HostContext<'_>,
    ) -> Result<JsValue, String> {
        let rhs = self.eval_expr(value, host)?;
        let final_val = if op == AssignOp::Assign {
            rhs
        } else {
            let lhs = self.eval_expr(target, host)?;
            let bin = match op {
                AssignOp::AddAssign => BinOp::Add,
                AssignOp::SubAssign => BinOp::Sub,
                AssignOp::MulAssign => BinOp::Mul,
                AssignOp::DivAssign => BinOp::Div,
                AssignOp::RemAssign => BinOp::Rem,
                AssignOp::BitAndAssign => BinOp::BitAnd,
                AssignOp::BitOrAssign => BinOp::BitOr,
                AssignOp::BitXorAssign => BinOp::BitXor,
                AssignOp::ShlAssign => BinOp::Shl,
                AssignOp::ShrAssign => BinOp::Shr,
                AssignOp::UShrAssign => BinOp::UShr,
                AssignOp::Assign => unreachable!(),
            };
            eval_binary_eager(bin, &lhs, &rhs)?
        };
        self.write_target(target, final_val, host)
    }

    pub(super) fn write_target(
        &mut self,
        target: &Expr,
        val: JsValue,
        host: &mut HostContext<'_>,
    ) -> Result<JsValue, String> {
        match target {
            Expr::Ident(name) => {
                self.set_var(name, val.clone());
                Ok(val)
            }
            Expr::Member { obj, prop, .. } => {
                let recv = self.eval_expr(obj, host)?;
                self.set_property_or_index(&recv, prop, val, host)
            }
            Expr::Index { obj, index, .. } => {
                let recv = self.eval_expr(obj, host)?;
                let key = self.eval_expr(index, host)?.to_js_string();
                self.set_property_or_index(&recv, &key, val, host)
            }
            Expr::SuperMember(prop) => es6::set_super_member(self, prop, val, host),
            _ => Err("ReferenceError: Invalid left-hand side in assignment".to_owned()),
        }
    }

    fn eval_binary(
        &mut self,
        op: BinOp,
        left: &Expr,
        right: &Expr,
        host: &mut HostContext<'_>,
    ) -> Result<JsValue, String> {
        let l = self.eval_expr(left, host)?;
        match op {
            BinOp::And => {
                return if l.is_truthy() {
                    self.eval_expr(right, host)
                } else {
                    Ok(l)
                }
            }
            BinOp::Or => {
                return if l.is_truthy() {
                    Ok(l)
                } else {
                    self.eval_expr(right, host)
                }
            }
            BinOp::Nullish => {
                return if l.is_nullish() {
                    self.eval_expr(right, host)
                } else {
                    Ok(l)
                }
            }
            _ => {}
        }
        let r = self.eval_expr(right, host)?;
        match op {
            BinOp::In => Ok(JsValue::Bool(es6::eval_in_op(self, &l, &r))),
            BinOp::Instanceof => Ok(JsValue::Bool(es6::eval_instanceof(self, &l, &r)?)),
            _ => eval_binary_eager(op, &l, &r),
        }
    }
}
