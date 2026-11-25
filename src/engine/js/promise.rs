use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use super::async_exec::resume_async_task;
use super::value::{HostContext, JsValue, MAX_JS_STEPS, MAX_MICROTASKS_PER_TURN};
use super::vm::JsVm;
use crate::engine::{ConsoleEntry, ConsoleLevel};

#[derive(Debug, Clone)]
pub enum PromiseStatus {
    Pending,
    Fulfilled(JsValue),
    Rejected(JsValue),
}

#[derive(Debug, Clone)]
pub struct PromiseAllState {
    pub remaining: usize,
    pub results: Vec<JsValue>,
}

#[derive(Debug, Clone)]
pub enum PromiseReaction {
    Then {
        on_fulfilled: Option<JsValue>,
        on_rejected: Option<JsValue>,
        next_promise: usize,
    },
    Finally {
        on_finally: JsValue,
        next_promise: usize,
    },
    FinallyWait {
        orig_ok: bool,
        orig_val: JsValue,
        next_promise: usize,
    },
    ForwardResolve {
        target_promise: usize,
    },
    AllItem {
        index: usize,
        state: Rc<RefCell<PromiseAllState>>,
        agg_promise: usize,
    },
    RaceItem {
        agg_promise: usize,
    },
    AwaitResume {
        task_id: usize,
    },
}

#[derive(Debug, Clone)]
pub struct PromiseEntry {
    pub status: PromiseStatus,
    pub locked: bool,
    pub reactions: Vec<PromiseReaction>,
}

#[derive(Debug, Clone)]
pub enum Microtask {
    React {
        settled_ok: bool,
        value: JsValue,
        reaction: PromiseReaction,
    },
    Call {
        callable: JsValue,
        args: Vec<JsValue>,
    },
}

#[derive(Debug, Default)]
pub struct PromiseTable {
    pub entries: Vec<PromiseEntry>,
    pub microtasks: VecDeque<Microtask>,
}

impl PromiseTable {
    #[inline]
    pub fn has_microtasks(&self) -> bool {
        !self.microtasks.is_empty()
    }
}

#[inline]
pub fn is_callable(val: &JsValue) -> bool {
    matches!(
        val,
        JsValue::Function(_) | JsValue::GlobalFn(_) | JsValue::PromiseResolver(_, _)
    )
}

pub fn alloc_pending_promise(vm: &mut JsVm) -> usize {
    let id = vm.promises.entries.len();
    vm.promises.entries.push(PromiseEntry {
        status: PromiseStatus::Pending,
        locked: false,
        reactions: Vec::new(),
    });
    id
}

pub fn alloc_resolved_promise(vm: &mut JsVm, val: JsValue) -> JsValue {
    if let JsValue::Promise(pid) = val {
        return JsValue::Promise(pid);
    }
    let id = vm.promises.entries.len();
    vm.promises.entries.push(PromiseEntry {
        status: PromiseStatus::Fulfilled(val),
        locked: true,
        reactions: Vec::new(),
    });
    JsValue::Promise(id)
}

pub fn alloc_rejected_promise(vm: &mut JsVm, err: JsValue) -> JsValue {
    let id = vm.promises.entries.len();
    vm.promises.entries.push(PromiseEntry {
        status: PromiseStatus::Rejected(err),
        locked: true,
        reactions: Vec::new(),
    });
    JsValue::Promise(id)
}

pub fn coerce_to_promise(vm: &mut JsVm, val: JsValue) -> usize {
    match val {
        JsValue::Promise(pid) => pid,
        other => match alloc_resolved_promise(vm, other) {
            JsValue::Promise(pid) => pid,
            _ => unreachable!(),
        },
    }
}

pub fn resolve_promise(vm: &mut JsVm, pid: usize, val: JsValue) {
    let Some(entry) = vm.promises.entries.get_mut(pid) else {
        return;
    };
    if entry.locked {
        return;
    }
    entry.locked = true;
    if let JsValue::Promise(inner_id) = val {
        if inner_id == pid {
            settle_promise_final(
                vm,
                pid,
                false,
                JsValue::Str("TypeError: Chaining cycle detected for promise".to_owned()),
            );
        } else {
            attach_reaction(vm, inner_id, PromiseReaction::ForwardResolve { target_promise: pid });
        }
        return;
    }
    settle_promise_final(vm, pid, true, val);
}

pub fn reject_promise(vm: &mut JsVm, pid: usize, err: JsValue) {
    let Some(entry) = vm.promises.entries.get_mut(pid) else {
        return;
    };
    if entry.locked {
        return;
    }
    entry.locked = true;
    settle_promise_final(vm, pid, false, err);
}

fn settle_promise_final(vm: &mut JsVm, pid: usize, settled_ok: bool, val: JsValue) {
    let Some(entry) = vm.promises.entries.get_mut(pid) else {
        return;
    };
    entry.status = if settled_ok {
        PromiseStatus::Fulfilled(val.clone())
    } else {
        PromiseStatus::Rejected(val.clone())
    };
    let reactions = std::mem::take(&mut entry.reactions);
    for reaction in reactions {
        vm.promises.microtasks.push_back(Microtask::React {
            settled_ok,
            value: val.clone(),
            reaction,
        });
    }
}

pub fn attach_reaction(vm: &mut JsVm, pid: usize, reaction: PromiseReaction) {
    let Some(entry) = vm.promises.entries.get_mut(pid) else {
        return;
    };
    match &entry.status {
        PromiseStatus::Pending => entry.reactions.push(reaction),
        PromiseStatus::Fulfilled(v) => {
            let value = v.clone();
            vm.promises.microtasks.push_back(Microtask::React {
                settled_ok: true,
                value,
                reaction,
            });
        }
        PromiseStatus::Rejected(e) => {
            let value = e.clone();
            vm.promises.microtasks.push_back(Microtask::React {
                settled_ok: false,
                value,
                reaction,
            });
        }
    }
}

pub fn new_promise(vm: &mut JsVm, args: &[JsValue], host: &mut HostContext<'_>) -> JsValue {
    let pid = alloc_pending_promise(vm);
    let Some(executor) = args.first().cloned().filter(is_callable) else {
        reject_promise(
            vm,
            pid,
            JsValue::Str("TypeError: Promise resolver is not a function".to_owned()),
        );
        return JsValue::Promise(pid);
    };
    let res_fn = JsValue::PromiseResolver(pid, true);
    let rej_fn = JsValue::PromiseResolver(pid, false);
    if let Err(err) = vm.invoke_callable(&executor, JsValue::Undefined, &[res_fn, rej_fn], host) {
        if vm.steps <= MAX_JS_STEPS {
            reject_promise(vm, pid, JsValue::Str(err));
        }
    }
    JsValue::Promise(pid)
}

pub fn call_promise_static(vm: &mut JsVm, method: &str, args: &[JsValue]) -> Option<JsValue> {
    let first = args.first().cloned().unwrap_or(JsValue::Undefined);
    match method {
        "resolve" => Some(alloc_resolved_promise(vm, first)),
        "reject" => Some(alloc_rejected_promise(vm, first)),
        "all" => {
            let JsValue::Array(arr) = first else {
                return Some(alloc_rejected_promise(
                    vm,
                    JsValue::Str("TypeError: Promise.all requires an array".to_owned()),
                ));
            };
            let items = arr.borrow().clone();
            if items.is_empty() {
                return Some(alloc_resolved_promise(
                    vm,
                    JsValue::Array(Rc::new(RefCell::new(Vec::new()))),
                ));
            }
            let agg_promise = alloc_pending_promise(vm);
            let total = items.len();
            let state = Rc::new(RefCell::new(PromiseAllState {
                remaining: total,
                results: vec![JsValue::Undefined; total],
            }));
            for (index, item) in items.into_iter().enumerate() {
                let item_pid = coerce_to_promise(vm, item);
                attach_reaction(
                    vm,
                    item_pid,
                    PromiseReaction::AllItem {
                        index,
                        state: Rc::clone(&state),
                        agg_promise,
                    },
                );
            }
            Some(JsValue::Promise(agg_promise))
        }
        "race" => {
            let JsValue::Array(arr) = first else {
                return Some(alloc_rejected_promise(
                    vm,
                    JsValue::Str("TypeError: Promise.race requires an array".to_owned()),
                ));
            };
            let items = arr.borrow().clone();
            let agg_promise = alloc_pending_promise(vm);
            for item in items {
                let item_pid = coerce_to_promise(vm, item);
                attach_reaction(vm, item_pid, PromiseReaction::RaceItem { agg_promise });
            }
            Some(JsValue::Promise(agg_promise))
        }
        _ => None,
    }
}

pub fn call_promise_method(vm: &mut JsVm, pid: usize, method: &str, args: &[JsValue]) -> Option<JsValue> {
    match method {
        "then" => {
            let on_fulfilled = args.first().cloned().filter(is_callable);
            let on_rejected = args.get(1).cloned().filter(is_callable);
            let next_promise = alloc_pending_promise(vm);
            attach_reaction(
                vm,
                pid,
                PromiseReaction::Then {
                    on_fulfilled,
                    on_rejected,
                    next_promise,
                },
            );
            Some(JsValue::Promise(next_promise))
        }
        "catch" => {
            let on_rejected = args.first().cloned().filter(is_callable);
            let next_promise = alloc_pending_promise(vm);
            attach_reaction(
                vm,
                pid,
                PromiseReaction::Then {
                    on_fulfilled: None,
                    on_rejected,
                    next_promise,
                },
            );
            Some(JsValue::Promise(next_promise))
        }
        "finally" => {
            let next_promise = alloc_pending_promise(vm);
            if let Some(on_finally) = args.first().cloned().filter(is_callable) {
                attach_reaction(
                    vm,
                    pid,
                    PromiseReaction::Finally {
                        on_finally,
                        next_promise,
                    },
                );
            } else {
                attach_reaction(
                    vm,
                    pid,
                    PromiseReaction::Then {
                        on_fulfilled: None,
                        on_rejected: None,
                        next_promise,
                    },
                );
            }
            Some(JsValue::Promise(next_promise))
        }
        _ => None,
    }
}

pub fn drain_microtasks(vm: &mut JsVm, host: &mut HostContext<'_>) {
    let mut executed = 0usize;
    while let Some(task) = vm.promises.microtasks.pop_front() {
        if vm.steps > MAX_JS_STEPS {
            vm.promises.microtasks.clear();
            break;
        }
        executed += 1;
        if executed > MAX_MICROTASKS_PER_TURN {
            vm.promises.microtasks.clear();
            host.console_logs.push(ConsoleEntry {
                level: ConsoleLevel::Error,
                message: format!(
                    "RangeError: Microtask queue limit ({MAX_MICROTASKS_PER_TURN}) exceeded"
                ),
            });
            break;
        }
        match task {
            Microtask::Call { callable, args } => {
                if let Err(err) = vm.invoke_callable(&callable, JsValue::Undefined, &args, host) {
                    host.console_logs.push(ConsoleEntry {
                        level: ConsoleLevel::Error,
                        message: err,
                    });
                }
            }
            Microtask::React {
                settled_ok,
                value,
                reaction,
            } => run_reaction(vm, settled_ok, value, reaction, host),
        }
    }
}

fn run_reaction(
    vm: &mut JsVm,
    settled_ok: bool,
    value: JsValue,
    reaction: PromiseReaction,
    host: &mut HostContext<'_>,
) {
    match reaction {
        PromiseReaction::Then {
            on_fulfilled,
            on_rejected,
            next_promise,
        } => {
            let cb = if settled_ok { on_fulfilled } else { on_rejected };
            match cb {
                Some(func) => match vm.invoke_callable(&func, JsValue::Undefined, &[value], host) {
                    Ok(res) => resolve_promise(vm, next_promise, res),
                    Err(err) => {
                        if vm.steps <= MAX_JS_STEPS {
                            reject_promise(vm, next_promise, JsValue::Str(err));
                        }
                    }
                },
                None if settled_ok => resolve_promise(vm, next_promise, value),
                None => reject_promise(vm, next_promise, value),
            }
        }
        PromiseReaction::Finally {
            on_finally,
            next_promise,
        } => match vm.invoke_callable(&on_finally, JsValue::Undefined, &[], host) {
            Ok(JsValue::Promise(fin_pid)) => {
                attach_reaction(
                    vm,
                    fin_pid,
                    PromiseReaction::FinallyWait {
                        orig_ok: settled_ok,
                        orig_val: value,
                        next_promise,
                    },
                );
            }
            Ok(_) if settled_ok => resolve_promise(vm, next_promise, value),
            Ok(_) => reject_promise(vm, next_promise, value),
            Err(err) => {
                if vm.steps <= MAX_JS_STEPS {
                    reject_promise(vm, next_promise, JsValue::Str(err));
                }
            }
        },
        PromiseReaction::FinallyWait {
            orig_ok,
            orig_val,
            next_promise,
        } => {
            if !settled_ok {
                reject_promise(vm, next_promise, value);
            } else if orig_ok {
                resolve_promise(vm, next_promise, orig_val);
            } else {
                reject_promise(vm, next_promise, orig_val);
            }
        }
        PromiseReaction::ForwardResolve { target_promise } => {
            if let Some(entry) = vm.promises.entries.get(target_promise) {
                if matches!(entry.status, PromiseStatus::Pending) {
                    settle_promise_final(vm, target_promise, settled_ok, value);
                }
            }
        }
        PromiseReaction::AllItem {
            index,
            state,
            agg_promise,
        } => {
            if settled_ok {
                let finished = {
                    let mut st = state.borrow_mut();
                    if index < st.results.len() {
                        st.results[index] = value;
                    }
                    if st.remaining > 0 {
                        st.remaining -= 1;
                    }
                    if st.remaining == 0 {
                        Some(std::mem::take(&mut st.results))
                    } else {
                        None
                    }
                };
                if let Some(results) = finished {
                    resolve_promise(vm, agg_promise, JsValue::Array(Rc::new(RefCell::new(results))));
                }
            } else {
                reject_promise(vm, agg_promise, value);
            }
        }
        PromiseReaction::RaceItem { agg_promise } => {
            if settled_ok {
                resolve_promise(vm, agg_promise, value);
            } else {
                reject_promise(vm, agg_promise, value);
            }
        }
        PromiseReaction::AwaitResume { task_id } => {
            let outcome = if settled_ok { Ok(value) } else { Err(value) };
            resume_async_task(vm, task_id, outcome, host);
        }
    }
}
