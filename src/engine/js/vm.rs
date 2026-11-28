use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

pub use super::value::{
    EnvRef, HostContext, JsClass, JsEventObj, JsFunc, JsValue, ListenerTarget, MAX_JS_ARRAY_LEN,
    MAX_JS_CALL_DEPTH, MAX_JS_STEPS, MAX_JS_STRING_BYTES,
};

use super::ast::{Expr, Stmt};
use super::async_exec::{
    snapshot_iter_vars, start_async_func, sync_iter_vars_back, AsyncTask,
};
use super::async_lower::stmt_has_closure;
use super::async_rt::AsyncScheduler;
use super::builtins_async::{call_builtin_global_with_vm, global_fn_token};
use super::es6;
use super::parser::parse_program;
use super::promise::{self, reject_promise, resolve_promise, Microtask, PromiseTable};
use crate::engine::{ConsoleEntry, ConsoleLevel};

#[derive(Debug)]
pub(super) enum FlowSignal {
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
    pub classes: Vec<JsClass>,
    pub super_class_stack: Vec<Option<usize>>,
    pub(super) ctor_class_stack: Vec<usize>,
    pub listeners: HashMap<(ListenerTarget, String), Vec<usize>>,
    pub prop_listeners: HashMap<(ListenerTarget, String), usize>,
    pub steps: usize,
    pub call_depth: usize,
    pub promises: PromiseTable,
    pub async_tasks: Vec<Option<AsyncTask>>,
    pub scheduler: AsyncScheduler,
}

impl Default for JsVm {
    fn default() -> Self {
        Self::new()
    }
}

impl JsVm {
    pub fn new() -> Self {
        let mut globals = HashMap::with_capacity(32);
        for (k, v) in [
            ("document", JsValue::Document),
            ("console", JsValue::Console),
            ("Math", JsValue::Math),
            ("JSON", JsValue::Json),
            ("localStorage", JsValue::StorageRef(true)),
            ("sessionStorage", JsValue::StorageRef(false)),
            ("Promise", JsValue::PromiseNamespace),
            ("Array", JsValue::ArrayNamespace),
            ("Object", JsValue::ObjectNamespace),
            ("Map", JsValue::MapNamespace),
            ("Set", JsValue::SetNamespace),
            ("performance", JsValue::Performance),
            ("Date", JsValue::Date),
            ("NaN", JsValue::Number(f64::NAN)),
            ("Infinity", JsValue::Number(f64::INFINITY)),
        ] {
            globals.insert(k.to_owned(), v);
        }
        for gfn in [
            "parseInt", "parseFloat", "isNaN", "isFinite", "String", "Number", "Boolean",
            "encodeURIComponent", "decodeURIComponent", "encodeURI", "decodeURI",
            "URL", "URLSearchParams", "RegExp", "Event", "CustomEvent", "matchMedia",
            "setTimeout", "clearTimeout", "setInterval", "clearInterval",
            "requestAnimationFrame", "cancelAnimationFrame", "queueMicrotask",
            "fetch", "scrollTo", "scroll", "scrollBy",
        ] {
            globals.insert(gfn.to_owned(), JsValue::GlobalFn(gfn));
        }
        let global_env = Rc::new(RefCell::new(globals));
        Self {
            env_stack: vec![Rc::clone(&global_env)],
            global_env,
            this_stack: vec![JsValue::Window],
            functions: Vec::new(),
            classes: Vec::new(),
            super_class_stack: Vec::new(),
            ctor_class_stack: Vec::new(),
            listeners: HashMap::new(),
            prop_listeners: HashMap::new(),
            steps: 0,
            call_depth: 0,
            promises: PromiseTable::default(),
            async_tasks: Vec::new(),
            scheduler: AsyncScheduler::new(),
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

    #[inline]
    pub fn alloc_pending_promise(&mut self) -> usize {
        promise::alloc_pending_promise(self)
    }

    #[inline]
    pub fn enqueue_microtask(&mut self, callable: JsValue, args: Vec<JsValue>) {
        self.promises.microtasks.push_back(Microtask::Call { callable, args });
    }

    #[inline]
    pub fn drain_microtasks(&mut self, host: &mut HostContext<'_>) {
        promise::drain_microtasks(self, host);
    }

    pub fn eval_script(&mut self, code: &str, host: &mut HostContext<'_>) -> Result<JsValue, String> {
        self.steps = 0;
        let stmts = parse_program(code)?;
        let out = match self.exec_stmts(&stmts, host) {
            Ok(FlowSignal::None(v) | FlowSignal::Return(v)) => Ok(v),
            Ok(FlowSignal::Break | FlowSignal::Continue) => Ok(JsValue::Undefined),
            Err(e) => {
                host.console_logs.push(ConsoleEntry {
                    level: ConsoleLevel::Error,
                    message: e.clone(),
                });
                Err(e)
            }
        };
        if out.is_ok() {
            self.drain_microtasks(host);
        }
        out
    }

    pub fn alloc_func_full(
        &mut self,
        params: Vec<String>,
        rest_param: Option<String>,
        body: Vec<Stmt>,
        is_async: bool,
        super_class: Option<usize>,
        bound_this: Option<JsValue>,
    ) -> usize {
        let id = self.functions.len();
        self.functions.push(JsFunc {
            params,
            rest_param,
            body,
            captured_env: self.env_stack.clone(),
            is_async,
            super_class,
            bound_this,
        });
        id
    }

    pub fn alloc_func(&mut self, params: Vec<String>, body: Vec<Stmt>) -> usize {
        self.alloc_func_full(params, None, body, false, None, None)
    }

    pub fn alloc_func_with_async(&mut self, params: Vec<String>, body: Vec<Stmt>, is_async: bool) -> usize {
        self.alloc_func_full(params, None, body, is_async, None, None)
    }

    pub fn invoke_callable(
        &mut self,
        callable: &JsValue,
        this_val: JsValue,
        args: &[JsValue],
        host: &mut HostContext<'_>,
    ) -> Result<JsValue, String> {
        match callable {
            JsValue::Function(fid) => self.call_func_id(*fid, this_val, args, host),
            JsValue::Class(cid) => Err(format!(
                "TypeError: Class constructor {} cannot be invoked without 'new'",
                self.classes.get(*cid).map_or("", |c| c.name.as_str())
            )),
            JsValue::GlobalFn(name) => call_builtin_global_with_vm(self, name, args, host),
            JsValue::PromiseResolver(pid, is_resolve) => {
                let arg0 = args.first().cloned().unwrap_or(JsValue::Undefined);
                if *is_resolve {
                    resolve_promise(self, *pid, arg0);
                } else {
                    reject_promise(self, *pid, arg0);
                }
                Ok(JsValue::Undefined)
            }
            _ => Ok(JsValue::Undefined),
        }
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
        let effective_this = func.bound_this.clone().unwrap_or(this_val);
        if func.is_async {
            return start_async_func(self, func, effective_this, args, host);
        }

        let scope = make_func_scope(&func, args);
        let super_cls = func.super_class;
        let mut new_stack = func.captured_env;
        new_stack.push(scope);

        let prev_stack = std::mem::replace(&mut self.env_stack, new_stack);
        self.this_stack.push(effective_this);
        self.super_class_stack.push(super_cls);
        self.call_depth += 1;
        let res = self.exec_stmts(&func.body, host);
        self.call_depth -= 1;
        self.super_class_stack.pop();
        self.this_stack.pop();
        self.env_stack = prev_stack;

        match res? {
            FlowSignal::Return(v) => Ok(v),
            _ => Ok(JsValue::Undefined),
        }
    }

    pub(super) fn define_var(&mut self, name: String, val: JsValue) {
        if let Some(top) = self.env_stack.last() {
            top.borrow_mut().insert(name, val);
        }
    }

    pub(super) fn lookup_var(&self, name: &str) -> Option<JsValue> {
        if name == "window" || name == "globalThis" || name == "self" {
            return Some(JsValue::Window);
        }
        for env in self.env_stack.iter().rev() {
            if let Some(v) = env.borrow().get(name) {
                return Some(v.clone());
            }
        }
        global_fn_token(name).map(JsValue::GlobalFn)
    }

    pub(super) fn set_var(&mut self, name: &str, val: JsValue) {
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
            if let Stmt::FuncDecl {
                name,
                params,
                rest_param,
                body,
                is_async,
            } = stmt
            {
                let fid = self.alloc_func_full(
                    params.clone(),
                    rest_param.clone(),
                    body.clone(),
                    *is_async,
                    None,
                    None,
                );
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

    pub(super) fn exec_stmt(&mut self, stmt: &Stmt, host: &mut HostContext<'_>) -> Result<FlowSignal, String> {
        self.tick()?;
        match stmt {
            Stmt::Empty | Stmt::FuncDecl { .. } => Ok(FlowSignal::None(JsValue::Undefined)),
            Stmt::ClassDecl(def) => {
                es6::define_class(self, def, true, host)?;
                Ok(FlowSignal::None(JsValue::Undefined))
            }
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
            Stmt::DoWhile { body, cond } => {
                let mut last = JsValue::Undefined;
                loop {
                    self.tick()?;
                    match self.exec_stmt(body, host)? {
                        FlowSignal::None(v) => last = v,
                        FlowSignal::Continue => {}
                        FlowSignal::Break => break,
                        FlowSignal::Return(v) => return Ok(FlowSignal::Return(v)),
                    }
                    if !self.eval_expr(cond, host)?.is_truthy() {
                        break;
                    }
                }
                Ok(FlowSignal::None(last))
            }
            Stmt::Switch { disc, cases } => {
                let dval = self.eval_expr(disc, host)?;
                let mut matched = None;
                let mut default_idx = None;
                for (i, c) in cases.iter().enumerate() {
                    match &c.test {
                        Some(t) if self.eval_expr(t, host)?.strict_eq(&dval) => {
                            matched = Some(i);
                            break;
                        }
                        None if default_idx.is_none() => default_idx = Some(i),
                        _ => {}
                    }
                }
                let Some(start) = matched.or(default_idx) else {
                    return Ok(FlowSignal::None(JsValue::Undefined));
                };
                let mut last = JsValue::Undefined;
                self.env_stack.push(Rc::new(RefCell::new(HashMap::new())));
                let res = (|| {
                    for c in cases.iter().skip(start) {
                        for s in &c.body {
                            match self.exec_stmt(s, host)? {
                                FlowSignal::None(v) => last = v,
                                FlowSignal::Break => return Ok(FlowSignal::None(last)),
                                other => return Ok(other),
                            }
                        }
                    }
                    Ok(FlowSignal::None(last))
                })();
                self.env_stack.pop();
                res
            }
            Stmt::For { init, cond, step, body } => self.exec_for(init.as_deref(), cond.as_ref(), step.as_ref(), body, host),
            Stmt::ForOf { var_name, iterable, body, is_in } => {
                let iter_val = self.eval_expr(iterable, host)?;
                let items = es6::collect_iterable_items(&iter_val, *is_in);
                let mut last = JsValue::Undefined;
                for item in items {
                    self.tick()?;
                    let mut scope = HashMap::with_capacity(2);
                    scope.insert(var_name.clone(), item);
                    self.env_stack.push(Rc::new(RefCell::new(scope)));
                    let step_res = self.exec_stmt(body, host);
                    self.env_stack.pop();
                    match step_res? {
                        FlowSignal::None(v) => last = v,
                        FlowSignal::Continue => continue,
                        FlowSignal::Break => break,
                        FlowSignal::Return(v) => return Ok(FlowSignal::Return(v)),
                    }
                }
                Ok(FlowSignal::None(last))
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
                        if let Some(c_stmts) = catch_body {
                            self.env_stack.push(Rc::new(RefCell::new(HashMap::new())));
                            if let Some(p) = catch_param {
                                self.define_var(p.clone(), JsValue::Str(err_msg));
                            }
                            let c_res = self.exec_stmts(c_stmts, host);
                            self.env_stack.pop();
                            c_res
                        } else {
                            Err(err_msg)
                        }
                    }
                };
                if self.steps > MAX_JS_STEPS {
                    return main_res;
                }
                if let Some(fin) = finally_body {
                    self.env_stack.push(Rc::new(RefCell::new(HashMap::new())));
                    let fin_res = self.exec_stmts(fin, host);
                    self.env_stack.pop();
                    match fin_res {
                        Err(fe) => return Err(fe),
                        Ok(FlowSignal::Return(v)) => return Ok(FlowSignal::Return(v)),
                        Ok(_) => {}
                    }
                }
                main_res
            }
            Stmt::Throw(expr) => Err(self.eval_expr(expr, host)?.to_js_string()),
            Stmt::Expr(expr) => Ok(FlowSignal::None(self.eval_expr(expr, host)?)),
        }
    }

    fn exec_for(
        &mut self,
        init: Option<&Stmt>,
        cond: Option<&Expr>,
        step: Option<&Expr>,
        body: &Stmt,
        host: &mut HostContext<'_>,
    ) -> Result<FlowSignal, String> {
        let loop_vars: Vec<String> = match init {
            Some(Stmt::VarDecl { decls }) if stmt_has_closure(body) => {
                decls.iter().map(|(n, _)| n.clone()).collect()
            }
            _ => Vec::new(),
        };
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
                let sig = if loop_vars.is_empty() {
                    self.exec_stmt(body, host)
                } else {
                    let snap = snapshot_iter_vars(self, &loop_vars);
                    self.env_stack.push(Rc::new(RefCell::new(snap)));
                    let r = self.exec_stmt(body, host);
                    sync_iter_vars_back(self);
                    self.env_stack.pop();
                    r
                }?;
                match sig {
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
}

pub(super) fn make_func_scope(func: &JsFunc, args: &[JsValue]) -> EnvRef {
    let mut scope = HashMap::with_capacity(func.params.len() + 4);
    for (i, p) in func.params.iter().enumerate() {
        scope.insert(p.clone(), args.get(i).cloned().unwrap_or(JsValue::Undefined));
    }
    if let Some(ref rest_name) = func.rest_param {
        let rest = if args.len() > func.params.len() {
            args[func.params.len()..].to_vec()
        } else {
            Vec::new()
        };
        scope.insert(
            rest_name.clone(),
            JsValue::Array(Rc::new(RefCell::new(rest))),
        );
    }
    Rc::new(RefCell::new(scope))
}
