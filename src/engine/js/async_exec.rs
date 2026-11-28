use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use super::ast::{Expr, Stmt};
use super::async_lower::{lower_async_stmts, stmt_contains_await, stmt_has_closure};
use super::async_unwind::{enter_finally_or_pop, make_body_block, unwind_abrupt_flow};
use super::promise::{
    alloc_pending_promise, attach_reaction, coerce_to_promise, reject_promise, resolve_promise,
    PromiseReaction,
};
use super::value::{EnvRef, HostContext, JsFunc, JsValue, MAX_JS_CALL_DEPTH, MAX_JS_STEPS};
use super::vm::JsVm;

#[derive(Debug, Clone)]
pub(super) enum ExecFlow {
    Normal,
    Return(JsValue),
    Break,
    Continue,
    Throw(JsValue, bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ForPhase {
    Init,
    Cond,
    Step,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TryStage {
    Trying,
    Catching,
    Finally,
}

#[derive(Debug, Clone)]
pub(super) enum AsyncFrame {
    Block {
        stmts: Vec<Stmt>,
        idx: usize,
        hoisted: bool,
        has_scope: bool,
    },
    While {
        cond: Expr,
        body: Box<Stmt>,
        in_body: bool,
        skip_first_cond: bool,
    },
    SwitchBlock {
        stmts: Vec<Stmt>,
        idx: usize,
        has_scope: bool,
    },
    For {
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        step: Option<Expr>,
        body: Box<Stmt>,
        phase: ForPhase,
        loop_vars: Vec<String>,
        per_iter_scope: bool,
    },
    ForOf {
        var_name: String,
        items: Vec<JsValue>,
        idx: usize,
        body: Box<Stmt>,
        has_iter_scope: bool,
    },
    TryCatch {
        catch_param: Option<String>,
        catch_body: Option<Vec<Stmt>>,
        finally_body: Option<Vec<Stmt>>,
        stage: TryStage,
        saved_flow: Option<ExecFlow>,
    },
}

#[derive(Debug)]
pub struct AsyncTask {
    pub(super) frames: Vec<AsyncFrame>,
    env_stack: Vec<EnvRef>,
    this_val: JsValue,
    result_promise: usize,
    pub(super) flow: ExecFlow,
    await_target: Option<String>,
    base_call_depth: usize,
}

pub fn start_async_func(
    vm: &mut JsVm,
    func: JsFunc,
    this_val: JsValue,
    args: &[JsValue],
    host: &mut HostContext<'_>,
) -> Result<JsValue, String> {
    let mut scope = HashMap::with_capacity(func.params.len() + 4);
    for (i, p) in func.params.iter().enumerate() {
        scope.insert(p.clone(), args.get(i).cloned().unwrap_or(JsValue::Undefined));
    }
    let mut env_stack = func.captured_env;
    env_stack.push(Rc::new(RefCell::new(scope)));

    let lowered = lower_async_stmts(&func.body);
    let result_promise = alloc_pending_promise(vm);
    let task_id = vm.async_tasks.len();
    vm.async_tasks.push(Some(AsyncTask {
        frames: vec![AsyncFrame::Block {
            stmts: lowered,
            idx: 0,
            hoisted: false,
            has_scope: false,
        }],
        env_stack,
        this_val,
        result_promise,
        flow: ExecFlow::Normal,
        await_target: None,
        base_call_depth: vm.call_depth + 1,
    }));
    drive_async_task(vm, task_id, host);
    Ok(JsValue::Promise(result_promise))
}

pub fn resume_async_task(
    vm: &mut JsVm,
    task_id: usize,
    outcome: Result<JsValue, JsValue>,
    host: &mut HostContext<'_>,
) {
    let Some(mut task) = vm.async_tasks.get_mut(task_id).and_then(Option::take) else {
        return;
    };
    match outcome {
        Ok(val) => {
            if let Some(var_name) = task.await_target.take() {
                if let Some(top) = task.env_stack.last() {
                    top.borrow_mut().insert(var_name, val);
                }
            }
            task.flow = ExecFlow::Normal;
        }
        Err(err) => {
            task.await_target = None;
            task.flow = ExecFlow::Throw(err, false);
        }
    }
    vm.async_tasks[task_id] = Some(task);
    drive_async_task(vm, task_id, host);
}

fn drive_async_task(vm: &mut JsVm, task_id: usize, host: &mut HostContext<'_>) {
    let Some(mut task) = vm.async_tasks[task_id].take() else {
        return;
    };
    let saved_depth = vm.call_depth;
    vm.call_depth = task.base_call_depth.min(MAX_JS_CALL_DEPTH);
    vm.this_stack.push(task.this_val.clone());
    std::mem::swap(&mut vm.env_stack, &mut task.env_stack);

    let suspended_on_pid = step_frames(vm, &mut task, host);

    std::mem::swap(&mut vm.env_stack, &mut task.env_stack);
    vm.this_stack.pop();
    vm.call_depth = saved_depth;

    if let Some(awaited_pid) = suspended_on_pid {
        vm.async_tasks[task_id] = Some(task);
        attach_reaction(vm, awaited_pid, PromiseReaction::AwaitResume { task_id });
    } else {
        let res_pid = task.result_promise;
        match task.flow {
            ExecFlow::Return(v) => resolve_promise(vm, res_pid, v),
            ExecFlow::Throw(e, _) => reject_promise(vm, res_pid, e),
            ExecFlow::Normal | ExecFlow::Break | ExecFlow::Continue => {
                resolve_promise(vm, res_pid, JsValue::Undefined);
            }
        }
    }
}

enum StepAct {
    Pop,
    RunSync(Stmt),
    Push(Box<AsyncFrame>, Option<EnvRef>),
    SuspendAwait(Expr, Option<String>),
    FinishTryOrCatch,
    FinishFinally,
}

fn step_frames(vm: &mut JsVm, task: &mut AsyncTask, host: &mut HostContext<'_>) -> Option<usize> {
    loop {
        if vm.steps > MAX_JS_STEPS {
            task.flow = ExecFlow::Throw(
                JsValue::Str(format!("RangeError: Maximum JS execution step limit ({MAX_JS_STEPS}) exceeded")),
                true,
            );
        }
        if task.frames.is_empty() {
            return None;
        }
        if !matches!(task.flow, ExecFlow::Normal) {
            unwind_abrupt_flow(vm, task, host);
            continue;
        }
        if let Err(err) = vm.tick() {
            task.flow = ExecFlow::Throw(JsValue::Str(err), true);
            continue;
        }
        let act = match step_top_frame(vm, task, host) {
            Ok(a) => a,
            Err(err) => {
                task.flow = ExecFlow::Throw(JsValue::Str(err), vm.steps > MAX_JS_STEPS);
                continue;
            }
        };
        match act {
            StepAct::Pop => {
                task.frames.pop();
            }
            StepAct::Push(fr, opt_env) => {
                if let Some(env) = opt_env {
                    vm.env_stack.push(env);
                }
                task.frames.push(*fr);
            }
            StepAct::RunSync(s) => {
                if let Err(ef) = exec_sync_into_flow(vm, &s, &mut task.flow, host) {
                    task.flow = ef;
                }
            }
            StepAct::SuspendAwait(await_expr, target_var) => match vm.eval_expr(&await_expr, host) {
                Ok(val) => {
                    let pid = coerce_to_promise(vm, val);
                    task.await_target = target_var;
                    return Some(pid);
                }
                Err(err) => task.flow = ExecFlow::Throw(JsValue::Str(err), vm.steps > MAX_JS_STEPS),
            },
            StepAct::FinishTryOrCatch => enter_finally_or_pop(vm, task),
            StepAct::FinishFinally => {
                if let Some(AsyncFrame::TryCatch {
                    saved_flow: Some(sf),
                    ..
                }) = task.frames.pop()
                {
                    task.flow = sf;
                }
            }
        }
    }
}

fn step_top_frame(
    vm: &mut JsVm,
    task: &mut AsyncTask,
    host: &mut HostContext<'_>,
) -> Result<StepAct, String> {
    let top_try = matches!(task.frames.last(), Some(AsyncFrame::TryCatch { .. }));
    if top_try {
        if let Some(AsyncFrame::TryCatch { stage, .. }) = task.frames.last() {
            return Ok(match stage {
                TryStage::Trying | TryStage::Catching => StepAct::FinishTryOrCatch,
                TryStage::Finally => StepAct::FinishFinally,
            });
        }
    }
    match task.frames.last_mut().unwrap() {
        AsyncFrame::Block {
            stmts,
            idx,
            hoisted,
            has_scope,
        } => {
            if !*hoisted {
                *hoisted = true;
                for s in stmts.iter() {
                    if let Stmt::FuncDecl { name, params, body, is_async } = s {
                        let fid = vm.alloc_func_with_async(params.clone(), body.clone(), *is_async);
                        vm.define_var(name.clone(), JsValue::Function(fid));
                    }
                }
            }
            if *idx >= stmts.len() {
                if *has_scope {
                    vm.env_stack.pop();
                }
                return Ok(StepAct::Pop);
            }
            let s = stmts[*idx].clone();
            *idx += 1;
            if let Some((await_expr, target_var)) = extract_await_stmt(&s) {
                return Ok(StepAct::SuspendAwait(await_expr, target_var));
            }
            dispatch_block_stmt(vm, task, s, host)
        }
        AsyncFrame::While {
            cond,
            body,
            in_body,
            skip_first_cond,
        } => {
            *in_body = false;
            let enter = if *skip_first_cond {
                *skip_first_cond = false;
                true
            } else {
                vm.eval_expr(cond, host)?.is_truthy()
            };
            if enter {
                *in_body = true;
                let (fr, env) = make_body_block((**body).clone());
                Ok(StepAct::Push(Box::new(fr), env))
            } else {
                Ok(StepAct::Pop)
            }
        }
        AsyncFrame::SwitchBlock { stmts, idx, has_scope } => {
            if *idx >= stmts.len() {
                if *has_scope {
                    vm.env_stack.pop();
                }
                return Ok(StepAct::Pop);
            }
            let s = stmts[*idx].clone();
            *idx += 1;
            if let Some((await_expr, target_var)) = extract_await_stmt(&s) {
                return Ok(StepAct::SuspendAwait(await_expr, target_var));
            }
            dispatch_block_stmt(vm, task, s, host)
        }
        AsyncFrame::For {
            init,
            cond,
            step,
            body,
            phase,
            loop_vars,
            per_iter_scope,
        } => {
            if *per_iter_scope {
                sync_iter_vars_back(vm);
                vm.env_stack.pop();
                *per_iter_scope = false;
            }
            match *phase {
                ForPhase::Init => {
                    *phase = ForPhase::Cond;
                    if let Some(i_stmt) = init.take() {
                        match vm.exec_stmt(&i_stmt, host)? {
                            super::vm::FlowSignal::Return(v) => {
                                task.flow = ExecFlow::Return(v);
                                return Ok(StepAct::Pop);
                            }
                            super::vm::FlowSignal::Break
                            | super::vm::FlowSignal::Continue
                            | super::vm::FlowSignal::None(_) => {}
                        }
                    }
                }
                ForPhase::Step => {
                    *phase = ForPhase::Cond;
                    if let Some(step_expr) = step.clone() {
                        vm.eval_expr(&step_expr, host)?;
                    }
                }
                ForPhase::Cond => {}
            }
            let cond_ok = match cond {
                Some(c) => vm.eval_expr(c, host)?.is_truthy(),
                None => true,
            };
            if !cond_ok {
                vm.env_stack.pop();
                return Ok(StepAct::Pop);
            }
            *phase = ForPhase::Step;
            if !loop_vars.is_empty() {
                *per_iter_scope = true;
                vm.env_stack.push(Rc::new(RefCell::new(snapshot_iter_vars(vm, loop_vars))));
            }
            let (fr, env) = make_body_block((**body).clone());
            Ok(StepAct::Push(Box::new(fr), env))
        }
        AsyncFrame::ForOf {
            var_name,
            items,
            idx,
            body,
            has_iter_scope,
        } => {
            if *has_iter_scope {
                vm.env_stack.pop();
                *has_iter_scope = false;
            }
            if *idx >= items.len() {
                return Ok(StepAct::Pop);
            }
            let val = items[*idx].clone();
            *idx += 1;
            let mut scope = HashMap::with_capacity(2);
            scope.insert(var_name.clone(), val);
            *has_iter_scope = true;
            vm.env_stack.push(Rc::new(RefCell::new(scope)));
            let (fr, env) = make_body_block((**body).clone());
            Ok(StepAct::Push(Box::new(fr), env))
        }
        AsyncFrame::TryCatch { .. } => unreachable!(),
    }
}

fn dispatch_block_stmt(
    vm: &mut JsVm,
    task: &mut AsyncTask,
    stmt: Stmt,
    host: &mut HostContext<'_>,
) -> Result<StepAct, String> {
    let needs_frame = matches!(
        &stmt,
        Stmt::Block(_)
            | Stmt::While { .. }
            | Stmt::DoWhile { .. }
            | Stmt::For { .. }
            | Stmt::ForOf { .. }
            | Stmt::TryCatch { .. }
    ) || (matches!(&stmt, Stmt::If { .. } | Stmt::Switch { .. }) && stmt_contains_await(&stmt));

    if !needs_frame {
        return Ok(StepAct::RunSync(stmt));
    }
    match stmt {
        Stmt::Block(inner) => Ok(StepAct::Push(
            Box::new(AsyncFrame::Block { stmts: inner, idx: 0, hoisted: false, has_scope: true }),
            Some(Rc::new(RefCell::new(HashMap::new()))),
        )),
        Stmt::If { cond, then_branch, else_branch } => {
            let chosen = if vm.eval_expr(&cond, host)?.is_truthy() {
                Some(*then_branch)
            } else {
                else_branch.map(|b| *b)
            };
            match chosen {
                Some(b) => {
                    let (fr, env) = make_body_block(b);
                    Ok(StepAct::Push(Box::new(fr), env))
                }
                None => Ok(StepAct::RunSync(Stmt::Empty)),
            }
        }
        Stmt::While { cond, body } => Ok(StepAct::Push(
            Box::new(AsyncFrame::While { cond, body, in_body: false, skip_first_cond: false }),
            None,
        )),
        Stmt::DoWhile { body, cond } => Ok(StepAct::Push(
            Box::new(AsyncFrame::While { cond, body, in_body: false, skip_first_cond: true }),
            None,
        )),
        Stmt::Switch { disc, cases } => {
            let dval = vm.eval_expr(&disc, host)?;
            let mut matched_idx: Option<usize> = None;
            let mut default_idx: Option<usize> = None;
            for (i, c) in cases.iter().enumerate() {
                match &c.test {
                    Some(t) => {
                        if vm.eval_expr(t, host)?.strict_eq(&dval) {
                            matched_idx = Some(i);
                            break;
                        }
                    }
                    None => {
                        if default_idx.is_none() {
                            default_idx = Some(i);
                        }
                    }
                }
            }
            if let Some(start) = matched_idx.or(default_idx) {
                let mut flat = Vec::new();
                for c in cases.into_iter().skip(start) {
                    flat.extend(c.body);
                }
                Ok(StepAct::Push(
                    Box::new(AsyncFrame::SwitchBlock { stmts: flat, idx: 0, has_scope: true }),
                    Some(Rc::new(RefCell::new(HashMap::new()))),
                ))
            } else {
                Ok(StepAct::RunSync(Stmt::Empty))
            }
        }
        Stmt::For { init, cond, step, body } => {
            let loop_vars = match init.as_deref() {
                Some(Stmt::VarDecl { decls }) if stmt_has_closure(&body) => {
                    decls.iter().map(|(n, _)| n.clone()).collect()
                }
                _ => Vec::new(),
            };
            Ok(StepAct::Push(
                Box::new(AsyncFrame::For {
                    init,
                    cond,
                    step,
                    body,
                    phase: ForPhase::Init,
                    loop_vars,
                    per_iter_scope: false,
                }),
                Some(Rc::new(RefCell::new(HashMap::new()))),
            ))
        }
        Stmt::ForOf { var_name, iterable, body, is_in } => {
            let iter_val = vm.eval_expr(&iterable, host)?;
            let items = collect_iterable_items(&iter_val, is_in);
            Ok(StepAct::Push(
                Box::new(AsyncFrame::ForOf { var_name, items, idx: 0, body, has_iter_scope: false }),
                None,
            ))
        }
        Stmt::TryCatch { try_body, catch_param, catch_body, finally_body } => {
            task.frames.push(AsyncFrame::TryCatch {
                catch_param,
                catch_body,
                finally_body,
                stage: TryStage::Trying,
                saved_flow: None,
            });
            Ok(StepAct::Push(
                Box::new(AsyncFrame::Block { stmts: try_body, idx: 0, hoisted: false, has_scope: true }),
                Some(Rc::new(RefCell::new(HashMap::new()))),
            ))
        }
        _ => unreachable!(),
    }
}

fn collect_iterable_items(iter_val: &JsValue, is_in: bool) -> Vec<JsValue> {
    match (iter_val, is_in) {
        (JsValue::Array(arr), false) => arr.borrow().clone(),
        (JsValue::Array(arr), true) => (0..arr.borrow().len()).map(|i| JsValue::Str(i.to_string())).collect(),
        (JsValue::Str(s), false) => s.chars().map(|c| JsValue::Str(c.to_string())).collect(),
        (JsValue::Object(obj), _) => obj
            .borrow()
            .iter()
            .map(|(k, v)| if is_in { JsValue::Str(k.clone()) } else { v.clone() })
            .collect(),
        _ => Vec::new(),
    }
}

fn extract_await_stmt(stmt: &Stmt) -> Option<(Expr, Option<String>)> {
    match stmt {
        Stmt::VarDecl { decls } if decls.len() == 1 => {
            if let (name, Some(Expr::Await(inner))) = &decls[0] {
                return Some((*inner.clone(), Some(name.clone())));
            }
            None
        }
        Stmt::Expr(Expr::Await(inner)) => Some((*inner.clone(), None)),
        _ => None,
    }
}

fn exec_sync_into_flow(
    vm: &mut JsVm,
    stmt: &Stmt,
    flow: &mut ExecFlow,
    host: &mut HostContext<'_>,
) -> Result<(), ExecFlow> {
    match vm.exec_stmt(stmt, host) {
        Ok(sig) => {
            *flow = match sig {
                super::vm::FlowSignal::None(_) => ExecFlow::Normal,
                super::vm::FlowSignal::Return(v) => ExecFlow::Return(v),
                super::vm::FlowSignal::Break => ExecFlow::Break,
                super::vm::FlowSignal::Continue => ExecFlow::Continue,
            };
            Ok(())
        }
        Err(err) => Err(ExecFlow::Throw(JsValue::Str(err), vm.steps > MAX_JS_STEPS)),
    }
}

pub(super) fn snapshot_iter_vars(vm: &JsVm, names: &[String]) -> HashMap<String, JsValue> {
    let mut map = HashMap::with_capacity(names.len());
    if let Some(top) = vm.env_stack.last() {
        let borrow = top.borrow();
        for name in names {
            if let Some(v) = borrow.get(name) {
                map.insert(name.clone(), v.clone());
            }
        }
    }
    map
}

pub(super) fn sync_iter_vars_back(vm: &JsVm) {
    let len = vm.env_stack.len();
    if len < 2 {
        return;
    }
    let inner = vm.env_stack[len - 1].borrow();
    let mut outer = vm.env_stack[len - 2].borrow_mut();
    for (k, v) in inner.iter() {
        if outer.contains_key(k) {
            outer.insert(k.clone(), v.clone());
        }
    }
}
