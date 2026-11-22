use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

pub use super::value::{
    EnvRef, HostContext, JsEventObj, JsFunc, JsValue, ListenerTarget, MAX_JS_ARRAY_LEN,
    MAX_JS_CALL_DEPTH, MAX_JS_STEPS, MAX_JS_STRING_BYTES,
};

use super::ast::{AssignOp, BinOp, Expr, Stmt, TemplateExprPart, UnaryOp, UpdateOp};
use super::builtins::{
    call_builtin_global, call_builtin_method, eval_builtin_member, is_global_builtin_fn,
};
use super::dom_bindings::{call_dom_method, eval_dom_member, set_dom_member};
use super::parser::parse_program;
use crate::engine::{ConsoleEntry, ConsoleLevel};

#[derive(Debug)]
enum FlowSignal {
    None(JsValue),
    Return(JsValue),
    Break,
    Continue,
}

#[derive(Debug)]
pub struct JsVm {
    pub global_env: EnvRef,
    pub env_stack: Vec<EnvRef>,
    pub this_stack: Vec<JsValue>,
    pub functions: Vec<JsFunc>,
    pub listeners: HashMap<(ListenerTarget, String), Vec<usize>>,
    pub prop_listeners: HashMap<(ListenerTarget, String), usize>,
    pub steps: usize,
    pub call_depth: usize,
}

impl Default for JsVm {
    fn default() -> Self {
        Self::new()
    }
}

impl JsVm {
    pub fn new() -> Self {
        let mut globals = HashMap::with_capacity(24);
        for (k, v) in [
            ("document", JsValue::Document), ("console", JsValue::Console),
            ("Math", JsValue::Math), ("JSON", JsValue::Json),
            ("localStorage", JsValue::StorageRef(true)), ("sessionStorage", JsValue::StorageRef(false)),
            ("NaN", JsValue::Number(f64::NAN)), ("Infinity", JsValue::Number(f64::INFINITY)),
        ] {
            globals.insert(k.to_owned(), v);
        }
        for gfn in ["parseInt", "parseFloat", "isNaN", "isFinite", "String", "Number", "Boolean"] {
            globals.insert(gfn.to_owned(), JsValue::GlobalFn(gfn));
        }
        let global_env = Rc::new(RefCell::new(globals));
        Self {
            env_stack: vec![Rc::clone(&global_env)],
            global_env,
            this_stack: vec![JsValue::Document],
            functions: Vec::new(),
            listeners: HashMap::new(),
            prop_listeners: HashMap::new(),
            steps: 0,
            call_depth: 0,
        }
    }

    #[inline]
    pub fn tick(&mut self) -> Result<(), String> {
        self.steps += 1;
        if self.steps > MAX_JS_STEPS {
            Err(format!("RangeError: Maximum JS execution step limit ({MAX_JS_STEPS}) exceeded"))
        } else {
            Ok(())
        }
    }

    pub fn eval_script(&mut self, code: &str, host: &mut HostContext<'_>) -> Result<JsValue, String> {
        self.steps = 0;
        let stmts = parse_program(code)?;
        match self.exec_stmts(&stmts, host) {
            Ok(FlowSignal::None(v) | FlowSignal::Return(v)) => Ok(v),
            Ok(FlowSignal::Break | FlowSignal::Continue) => Ok(JsValue::Undefined),
            Err(e) => {
                host.console_logs.push(ConsoleEntry {
                    level: ConsoleLevel::Error,
                    message: e.clone(),
                });
                Err(e)
            }
        }
    }

    pub fn alloc_func(&mut self, params: Vec<String>, body: Vec<Stmt>) -> usize {
        let id = self.functions.len();
        self.functions.push(JsFunc {
            params,
            body,
            captured_env: self.env_stack.clone(),
        });
        id
    }

    pub fn call_func_id(
        &mut self,
        func_id: usize,
        this_val: JsValue,
        args: &[JsValue],
        host: &mut HostContext<'_>,
    ) -> Result<JsValue, String> {
        self.tick()?;
        if self.call_depth >= MAX_JS_CALL_DEPTH {
            return Err(format!("RangeError: Maximum JS call stack depth ({MAX_JS_CALL_DEPTH}) exceeded"));
        }
        let func = self
            .functions
            .get(func_id)
            .cloned()
            .ok_or_else(|| "TypeError: Invalid function reference".to_owned())?;

        let mut scope = HashMap::with_capacity(func.params.len() + 4);
        for (i, p) in func.params.iter().enumerate() {
            scope.insert(p.clone(), args.get(i).cloned().unwrap_or(JsValue::Undefined));
        }
        let mut new_stack = func.captured_env;
        new_stack.push(Rc::new(RefCell::new(scope)));

        let prev_stack = std::mem::replace(&mut self.env_stack, new_stack);
        self.this_stack.push(this_val);
        self.call_depth += 1;
        let res = self.exec_stmts(&func.body, host);
        self.call_depth -= 1;
        self.this_stack.pop();
        self.env_stack = prev_stack;

        match res? {
            FlowSignal::Return(v) => Ok(v),
            _ => Ok(JsValue::Undefined),
        }
    }

    fn define_var(&mut self, name: String, val: JsValue) {
        if let Some(top) = self.env_stack.last() {
            top.borrow_mut().insert(name, val);
        }
    }

    fn lookup_var(&self, name: &str) -> Option<JsValue> {
        if name == "window" || name == "globalThis" {
            return Some(JsValue::Document);
        }
        for env in self.env_stack.iter().rev() {
            if let Some(v) = env.borrow().get(name) {
                return Some(v.clone());
            }
        }
        if is_global_builtin_fn(name) {
            return Some(JsValue::GlobalFn(match name {
                "parseInt" => "parseInt",
                "parseFloat" => "parseFloat",
                "isNaN" => "isNaN",
                "isFinite" => "isFinite",
                "Number" => "Number",
                "Boolean" => "Boolean",
                _ => "String",
            }));
        }
        None
    }

    fn set_var(&mut self, name: &str, val: JsValue) {
        for env in self.env_stack.iter().rev() {
            if env.borrow().contains_key(name) {
                env.borrow_mut().insert(name.to_owned(), val);
                return;
            }
        }
        self.global_env.borrow_mut().insert(name.to_owned(), val);
    }

    fn exec_stmts(&mut self, stmts: &[Stmt], host: &mut HostContext<'_>) -> Result<FlowSignal, String> {
        for stmt in stmts {
            if let Stmt::FuncDecl { name, params, body } = stmt {
                let fid = self.alloc_func(params.clone(), body.clone());
                self.define_var(name.clone(), JsValue::Function(fid));
            }
        }
        let mut last = JsValue::Undefined;
        for stmt in stmts {
            match self.exec_stmt(stmt, host)? {
                FlowSignal::None(v) => last = v,
                other => return Ok(other),
            }
        }
        Ok(FlowSignal::None(last))
    }

    fn exec_stmt(&mut self, stmt: &Stmt, host: &mut HostContext<'_>) -> Result<FlowSignal, String> {
        self.tick()?;
        match stmt {
            Stmt::Empty | Stmt::FuncDecl { .. } => Ok(FlowSignal::None(JsValue::Undefined)),
            Stmt::Block(stmts) => {
                self.env_stack.push(Rc::new(RefCell::new(HashMap::new())));
                let res = self.exec_stmts(stmts, host);
                self.env_stack.pop();
                res
            }
            Stmt::VarDecl { decls } => {
                for (name, init) in decls {
                    let v = match init {
                        Some(e) => self.eval_expr(e, host)?,
                        None => JsValue::Undefined,
                    };
                    self.define_var(name.clone(), v);
                }
                Ok(FlowSignal::None(JsValue::Undefined))
            }
            Stmt::If { cond, then_branch, else_branch } => {
                if self.eval_expr(cond, host)?.is_truthy() {
                    self.exec_stmt(then_branch, host)
                } else if let Some(eb) = else_branch {
                    self.exec_stmt(eb, host)
                } else {
                    Ok(FlowSignal::None(JsValue::Undefined))
                }
            }
            Stmt::While { cond, body } => {
                let mut last = JsValue::Undefined;
                while self.eval_expr(cond, host)?.is_truthy() {
                    self.tick()?;
                    match self.exec_stmt(body, host)? {
                        FlowSignal::None(v) => last = v,
                        FlowSignal::Continue => continue,
                        FlowSignal::Break => break,
                        FlowSignal::Return(v) => return Ok(FlowSignal::Return(v)),
                    }
                }
                Ok(FlowSignal::None(last))
            }
            Stmt::For { init, cond, step, body } => {
                self.env_stack.push(Rc::new(RefCell::new(HashMap::new())));
                let res = (|| {
                    if let Some(i) = init {
                        self.exec_stmt(i, host)?;
                    }
                    let mut last = JsValue::Undefined;
                    loop {
                        self.tick()?;
                        if let Some(c) = cond {
                            if !self.eval_expr(c, host)?.is_truthy() {
                                break;
                            }
                        }
                        match self.exec_stmt(body, host)? {
                            FlowSignal::None(v) => last = v,
                            FlowSignal::Continue => {}
                            FlowSignal::Break => break,
                            FlowSignal::Return(v) => return Ok(FlowSignal::Return(v)),
                        }
                        if let Some(s) = step {
                            self.eval_expr(s, host)?;
                        }
                    }
                    Ok(FlowSignal::None(last))
                })();
                self.env_stack.pop();
                res
            }
            Stmt::ForOf { var_name, iterable, body, is_in } => {
                let iter_val = self.eval_expr(iterable, host)?;
                let items: Vec<JsValue> = match (&iter_val, *is_in) {
                    (JsValue::Array(arr), false) => arr.borrow().clone(),
                    (JsValue::Array(arr), true) => (0..arr.borrow().len()).map(|i| JsValue::Str(i.to_string())).collect(),
                    (JsValue::Str(s), false) => s.chars().map(|c| JsValue::Str(c.to_string())).collect(),
                    (JsValue::Object(obj), _) => obj.borrow().iter().map(|(k, v)| if *is_in { JsValue::Str(k.clone()) } else { v.clone() }).collect(),
                    _ => Vec::new(),
                };
                self.env_stack.push(Rc::new(RefCell::new(HashMap::new())));
                let res = (|| {
                    let mut last = JsValue::Undefined;
                    for item in items {
                        self.tick()?;
                        self.define_var(var_name.clone(), item);
                        match self.exec_stmt(body, host)? {
                            FlowSignal::None(v) => last = v,
                            FlowSignal::Continue => continue,
                            FlowSignal::Break => break,
                            FlowSignal::Return(v) => return Ok(FlowSignal::Return(v)),
                        }
                    }
                    Ok(FlowSignal::None(last))
                })();
                self.env_stack.pop();
                res
            }
            Stmt::Return(expr) => {
                let v = match expr {
                    Some(e) => self.eval_expr(e, host)?,
                    None => JsValue::Undefined,
                };
                Ok(FlowSignal::Return(v))
            }
            Stmt::Break => Ok(FlowSignal::Break),
            Stmt::Continue => Ok(FlowSignal::Continue),
            Stmt::TryCatch { try_body, catch_param, catch_body, finally_body } => {
                self.env_stack.push(Rc::new(RefCell::new(HashMap::new())));
                let try_res = self.exec_stmts(try_body, host);
                self.env_stack.pop();
                let main_res = match try_res {
                    Ok(sig) => Ok(sig),
                    Err(err_msg) if self.steps > MAX_JS_STEPS => return Err(err_msg),
                    Err(err_msg) => {
                        self.env_stack.push(Rc::new(RefCell::new(HashMap::new())));
                        if let Some(p) = catch_param {
                            self.define_var(p.clone(), JsValue::Str(err_msg));
                        }
                        let c_res = self.exec_stmts(catch_body, host);
                        self.env_stack.pop();
                        c_res
                    }
                };
                if self.steps > MAX_JS_STEPS {
                    return main_res;
                }
                if let Some(fin) = finally_body {
                    self.env_stack.push(Rc::new(RefCell::new(HashMap::new())));
                    let fin_res = self.exec_stmts(fin, host);
                    self.env_stack.pop();
                    if self.steps > MAX_JS_STEPS {
                        return fin_res;
                    }
                }
                main_res
            }
            Stmt::Throw(expr) => Err(self.eval_expr(expr, host)?.to_js_string()),
            Stmt::Expr(expr) => Ok(FlowSignal::None(self.eval_expr(expr, host)?)),
        }
    }

    pub fn eval_expr(&mut self, expr: &Expr, host: &mut HostContext<'_>) -> Result<JsValue, String> {
        self.tick()?;
        match expr {
            Expr::Number(n) => Ok(JsValue::Number(*n)),
            Expr::Str(s) => Ok(JsValue::Str(s.clone())),
            Expr::Bool(b) => Ok(JsValue::Bool(*b)),
            Expr::Null => Ok(JsValue::Null),
            Expr::Undefined => Ok(JsValue::Undefined),
            Expr::This => Ok(self.this_stack.last().cloned().unwrap_or(JsValue::Document)),
            Expr::Ident(name) => Ok(self.lookup_var(name).unwrap_or(JsValue::Undefined)),
            Expr::Template(parts) => {
                let mut out = String::new();
                for p in parts {
                    match p {
                        TemplateExprPart::Lit(s) => out.push_str(s),
                        TemplateExprPart::Expr(e) => out.push_str(&self.eval_expr(e, host)?.to_js_string()),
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
                    vec.push(self.eval_expr(it, host)?);
                }
                Ok(JsValue::Array(Rc::new(RefCell::new(vec))))
            }
            Expr::Object(props) => {
                let mut vec: Vec<(String, JsValue)> = Vec::with_capacity(props.len());
                for (k, v_expr) in props {
                    let v = self.eval_expr(v_expr, host)?;
                    if let Some((_, existing)) = vec.iter_mut().find(|(ek, _)| ek == k) {
                        *existing = v;
                    } else {
                        vec.push((k.clone(), v));
                    }
                }
                Ok(JsValue::Object(Rc::new(RefCell::new(vec))))
            }
            Expr::Func { name, params, body } => {
                let fid = self.alloc_func(params.clone(), body.clone());
                if let Some(n) = name {
                    self.define_var(n.clone(), JsValue::Function(fid));
                }
                Ok(JsValue::Function(fid))
            }
            Expr::Member { obj, prop, optional } => {
                let target = self.eval_expr(obj, host)?;
                if *optional && target.is_nullish() {
                    return Ok(JsValue::Undefined);
                }
                self.get_property(&target, prop, host)
            }
            Expr::Index { obj, index, optional } => {
                let target = self.eval_expr(obj, host)?;
                if *optional && target.is_nullish() {
                    return Ok(JsValue::Undefined);
                }
                let key = self.eval_expr(index, host)?;
                self.get_index(&target, &key, host)
            }
            Expr::Call { callee, args } | Expr::New { callee, args } => self.eval_call(callee, args, host),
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
                    UnaryOp::Typeof => JsValue::Str(v.typeof_str().to_owned()),
                    UnaryOp::Void => JsValue::Undefined,
                })
            }
            Expr::Update { op, target, prefix } => self.eval_update(*op, target, *prefix, host),
            Expr::Binary { op, left, right } => self.eval_binary(*op, left, right, host),
            Expr::Assign { op, target, value } => self.eval_assign(*op, target, value, host),
            Expr::Ternary { cond, then_expr, else_expr } => {
                if self.eval_expr(cond, host)?.is_truthy() {
                    self.eval_expr(then_expr, host)
                } else {
                    self.eval_expr(else_expr, host)
                }
            }
        }
    }

    pub fn get_property(&mut self, target: &JsValue, prop: &str, host: &mut HostContext<'_>) -> Result<JsValue, String> {
        if let Some(v) = eval_dom_member(self, target, prop, host)? {
            return Ok(v);
        }
        if let Some(v) = eval_builtin_member(target, prop, host)? {
            return Ok(v);
        }
        if let JsValue::Object(map) = target {
            if let Some((_, v)) = map.borrow().iter().find(|(k, _)| k == prop) {
                return Ok(v.clone());
            }
        }
        Ok(JsValue::Undefined)
    }

    fn get_index(&mut self, target: &JsValue, key: &JsValue, host: &mut HostContext<'_>) -> Result<JsValue, String> {
        let idx = key.to_number();
        if idx >= 0.0 && idx.fract() == 0.0 {
            match target {
                JsValue::Array(arr) => return Ok(arr.borrow().get(idx as usize).cloned().unwrap_or(JsValue::Undefined)),
                JsValue::Str(s) => return Ok(s.chars().nth(idx as usize).map(|c| JsValue::Str(c.to_string())).unwrap_or(JsValue::Undefined)),
                _ => {}
            }
        }
        self.get_property(target, &key.to_js_string(), host)
    }

    fn set_property_or_index(&mut self, target: &JsValue, prop: &str, val: JsValue, host: &mut HostContext<'_>) -> Result<JsValue, String> {
        if set_dom_member(self, target, prop, val.clone(), host)? {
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
                let map = if *is_local { &mut *host.local_storage } else { &mut *host.session_storage };
                if map.len() < 512 || map.contains_key(prop) {
                    map.insert(prop.to_owned(), s);
                    *host.storage_dirty = true;
                }
            }
            _ => {}
        }
        Ok(val)
    }

    fn eval_call(&mut self, callee: &Expr, arg_exprs: &[Expr], host: &mut HostContext<'_>) -> Result<JsValue, String> {
        let mut args = Vec::with_capacity(arg_exprs.len());
        for a in arg_exprs {
            args.push(self.eval_expr(a, host)?);
        }
        if let Expr::Member { obj, prop, optional } = callee {
            let receiver = self.eval_expr(obj, host)?;
            if *optional && receiver.is_nullish() {
                return Ok(JsValue::Undefined);
            }
            if let Some(res) = call_dom_method(self, &receiver, prop, &args, host)? {
                return Ok(res);
            }
            if let Some(res) = call_builtin_method(self, &receiver, prop, &args, host)? {
                return Ok(res);
            }
            return match self.get_property(&receiver, prop, host)? {
                JsValue::Function(fid) => self.call_func_id(fid, receiver, &args, host),
                JsValue::GlobalFn(name) => call_builtin_global(name, &args),
                _ => Ok(JsValue::Undefined),
            };
        }
        match self.eval_expr(callee, host)? {
            JsValue::Function(fid) => self.call_func_id(fid, JsValue::Document, &args, host),
            JsValue::GlobalFn(name) => call_builtin_global(name, &args),
            _ => Ok(JsValue::Undefined),
        }
    }

    fn eval_update(&mut self, op: UpdateOp, target: &Expr, prefix: bool, host: &mut HostContext<'_>) -> Result<JsValue, String> {
        let old_num = self.eval_expr(target, host)?.to_number();
        let new_num = match op {
            UpdateOp::Inc => old_num + 1.0,
            UpdateOp::Dec => old_num - 1.0,
        };
        self.write_target(target, JsValue::Number(new_num), host)?;
        Ok(JsValue::Number(if prefix { new_num } else { old_num }))
    }

    fn eval_assign(&mut self, op: AssignOp, target: &Expr, value: &Expr, host: &mut HostContext<'_>) -> Result<JsValue, String> {
        let rhs = self.eval_expr(value, host)?;
        let final_val = if op == AssignOp::Assign {
            rhs
        } else {
            let lhs = self.eval_expr(target, host)?;
            match op {
                AssignOp::AddAssign => self.add_values(&lhs, &rhs)?,
                AssignOp::SubAssign => JsValue::Number(lhs.to_number() - rhs.to_number()),
                AssignOp::MulAssign => JsValue::Number(lhs.to_number() * rhs.to_number()),
                AssignOp::DivAssign => JsValue::Number(lhs.to_number() / rhs.to_number()),
                AssignOp::RemAssign => JsValue::Number(lhs.to_number() % rhs.to_number()),
                AssignOp::Assign => rhs,
            }
        };
        self.write_target(target, final_val, host)
    }

    fn write_target(&mut self, target: &Expr, val: JsValue, host: &mut HostContext<'_>) -> Result<JsValue, String> {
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
            _ => Err("ReferenceError: Invalid left-hand side in assignment".to_owned()),
        }
    }

    fn add_values(&self, l: &JsValue, r: &JsValue) -> Result<JsValue, String> {
        if matches!(l, JsValue::Str(_)) || matches!(r, JsValue::Str(_)) {
            let mut s = l.to_js_string();
            let rs = r.to_js_string();
            if s.len() + rs.len() > MAX_JS_STRING_BYTES {
                return Err("RangeError: Maximum JS string length exceeded".to_owned());
            }
            s.push_str(&rs);
            Ok(JsValue::Str(s))
        } else {
            Ok(JsValue::Number(l.to_number() + r.to_number()))
        }
    }

    fn eval_binary(&mut self, op: BinOp, left: &Expr, right: &Expr, host: &mut HostContext<'_>) -> Result<JsValue, String> {
        let l = self.eval_expr(left, host)?;
        match op {
            BinOp::And => return if l.is_truthy() { self.eval_expr(right, host) } else { Ok(l) },
            BinOp::Or => return if l.is_truthy() { Ok(l) } else { self.eval_expr(right, host) },
            BinOp::Nullish => return if l.is_nullish() { self.eval_expr(right, host) } else { Ok(l) },
            _ => {}
        }
        let r = self.eval_expr(right, host)?;
        Ok(match op {
            BinOp::Add => self.add_values(&l, &r)?,
            BinOp::Sub => JsValue::Number(l.to_number() - r.to_number()),
            BinOp::Mul => JsValue::Number(l.to_number() * r.to_number()),
            BinOp::Div => JsValue::Number(l.to_number() / r.to_number()),
            BinOp::Rem => JsValue::Number(l.to_number() % r.to_number()),
            BinOp::Pow => JsValue::Number(l.to_number().powf(r.to_number())),
            BinOp::Eq => JsValue::Bool(l.loose_eq(&r)),
            BinOp::StrictEq => JsValue::Bool(l.strict_eq(&r)),
            BinOp::Ne => JsValue::Bool(!l.loose_eq(&r)),
            BinOp::StrictNe => JsValue::Bool(!l.strict_eq(&r)),
            BinOp::Lt => JsValue::Bool(cmp_lt(&l, &r)),
            BinOp::Le => JsValue::Bool(cmp_le(&l, &r)),
            BinOp::Gt => JsValue::Bool(cmp_lt(&r, &l)),
            BinOp::Ge => JsValue::Bool(cmp_le(&r, &l)),
            BinOp::In => {
                let k = l.to_js_string();
                let has = match r {
                    JsValue::Object(m) => m.borrow().iter().any(|(ek, _)| ek == &k),
                    JsValue::Array(a) => k.parse::<usize>().is_ok_and(|i| i < a.borrow().len()),
                    _ => false,
                };
                JsValue::Bool(has)
            }
            BinOp::Instanceof => JsValue::Bool(false),
            BinOp::And | BinOp::Or | BinOp::Nullish => unreachable!(),
        })
    }
}

fn cmp_lt(a: &JsValue, b: &JsValue) -> bool {
    match (a, b) {
        (JsValue::Str(sa), JsValue::Str(sb)) => sa < sb,
        _ => a.to_number() < b.to_number(),
    }
}

fn cmp_le(a: &JsValue, b: &JsValue) -> bool {
    match (a, b) {
        (JsValue::Str(sa), JsValue::Str(sb)) => sa <= sb,
        _ => a.to_number() <= b.to_number(),
    }
}
