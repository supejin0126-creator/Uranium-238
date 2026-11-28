use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use super::async_exec::{
    sync_iter_vars_back, AsyncFrame, AsyncTask, ExecFlow, ForPhase, TryStage,
};
use super::value::{EnvRef, JsValue, MAX_JS_STEPS};
use super::vm::JsVm;
use super::ast::Stmt;

pub(super) fn make_body_block(body: Stmt) -> (AsyncFrame, Option<EnvRef>) {
    match body {
        Stmt::Block(inner) => (
            AsyncFrame::Block {
                stmts: inner,
                idx: 0,
                hoisted: false,
                has_scope: true,
            },
            Some(Rc::new(RefCell::new(HashMap::new()))),
        ),
        other => (
            AsyncFrame::Block {
                stmts: vec![other],
                idx: 0,
                hoisted: false,
                has_scope: false,
            },
            None,
        ),
    }
}

pub(super) fn push_scoped_block(task: &mut AsyncTask, vm: &mut JsVm, stmts: Vec<Stmt>, scope: EnvRef) {
    vm.env_stack.push(scope);
    task.frames.push(AsyncFrame::Block {
        stmts,
        idx: 0,
        hoisted: false,
        has_scope: true,
    });
}

pub(super) fn unwind_abrupt_flow(
    vm: &mut JsVm,
    task: &mut AsyncTask,
    host: &mut super::value::HostContext<'_>,
) {
    let Some(frame) = task.frames.last_mut() else {
        return;
    };
    match frame {
        AsyncFrame::Block { has_scope, .. } => {
            if *has_scope {
                vm.env_stack.pop();
            }
            task.frames.pop();
        }
        AsyncFrame::SwitchBlock { has_scope, .. } => {
            if *has_scope {
                vm.env_stack.pop();
            }
            if matches!(task.flow, ExecFlow::Break) {
                task.flow = ExecFlow::Normal;
            }
            task.frames.pop();
        }
        AsyncFrame::While { .. } => match &task.flow {
            ExecFlow::Continue => task.flow = ExecFlow::Normal,
            ExecFlow::Break => {
                task.flow = ExecFlow::Normal;
                task.frames.pop();
            }
            _ => {
                task.frames.pop();
            }
        },
        AsyncFrame::For {
            step,
            phase,
            per_iter_scope,
            ..
        } => {
            if *per_iter_scope {
                sync_iter_vars_back(vm);
                vm.env_stack.pop();
                *per_iter_scope = false;
            }
            match &task.flow {
                ExecFlow::Continue => {
                    task.flow = ExecFlow::Normal;
                    if let Some(step_expr) = step.clone() {
                        if let Err(err) = vm.eval_expr(&step_expr, host) {
                            task.flow = ExecFlow::Throw(JsValue::Str(err), vm.steps > MAX_JS_STEPS);
                            return;
                        }
                    }
                    *phase = ForPhase::Cond;
                }
                ExecFlow::Break => {
                    task.flow = ExecFlow::Normal;
                    vm.env_stack.pop();
                    task.frames.pop();
                }
                _ => {
                    vm.env_stack.pop();
                    task.frames.pop();
                }
            }
        }
        AsyncFrame::ForOf { has_iter_scope, .. } => {
            if *has_iter_scope {
                vm.env_stack.pop();
                *has_iter_scope = false;
            }
            match &task.flow {
                ExecFlow::Continue => task.flow = ExecFlow::Normal,
                ExecFlow::Break => {
                    task.flow = ExecFlow::Normal;
                    task.frames.pop();
                }
                _ => {
                    task.frames.pop();
                }
            }
        }
        AsyncFrame::TryCatch {
            catch_param,
            catch_body,
            stage,
            saved_flow,
            ..
        } => {
            if matches!(&task.flow, ExecFlow::Throw(_, true)) {
                task.frames.pop();
                return;
            }
            let catch_info = if *stage == TryStage::Trying {
                if let ExecFlow::Throw(err_val, false) = &task.flow {
                    catch_body
                        .clone()
                        .map(|cb| (err_val.clone(), catch_param.clone(), cb))
                } else {
                    None
                }
            } else {
                None
            };
            if let Some((ev, cp, cbody)) = catch_info {
                let mut scope = HashMap::new();
                if let Some(p) = cp {
                    scope.insert(p, ev);
                }
                *stage = TryStage::Catching;
                *saved_flow = None;
                task.flow = ExecFlow::Normal;
                push_scoped_block(task, vm, cbody, Rc::new(RefCell::new(scope)));
                return;
            }
            match *stage {
                TryStage::Trying | TryStage::Catching => enter_finally_or_pop(vm, task),
                TryStage::Finally => {
                    task.frames.pop();
                }
            }
        }
    }
}

pub(super) fn enter_finally_or_pop(vm: &mut JsVm, task: &mut AsyncTask) {
    let fbody = match task.frames.last_mut() {
        Some(AsyncFrame::TryCatch {
            finally_body,
            stage,
            saved_flow,
            ..
        }) => {
            let fb = finally_body.clone();
            if fb.is_some() {
                *saved_flow = Some(std::mem::replace(&mut task.flow, ExecFlow::Normal));
                *stage = TryStage::Finally;
            }
            fb
        }
        _ => None,
    };
    if let Some(fb) = fbody {
        push_scoped_block(task, vm, fb, Rc::new(RefCell::new(HashMap::new())));
    } else {
        task.frames.pop();
    }
}
