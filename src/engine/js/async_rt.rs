use std::collections::HashMap;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::value::{
    HostContext, JsValue, MAX_ACTIVE_TIMERS, MAX_RAF_QUEUE, MAX_TIMERS_PER_TICK, RAF_FRAME_MS,
};
use super::vm::JsVm;
use crate::engine::{ConsoleEntry, ConsoleLevel, JsFetchRequest};

#[derive(Debug, Clone)]
pub struct TimerEntry {
    pub id: u64,
    pub due_ms: u64,
    pub interval_ms: Option<u64>,
    pub callback: JsValue,
    pub args: Vec<JsValue>,
}

#[derive(Debug, Clone)]
pub struct RafEntry {
    pub id: u64,
    pub due_ms: u64,
    pub callback: JsValue,
}

#[derive(Debug)]
pub struct AsyncScheduler {
    pub timers: Vec<TimerEntry>,
    pub running_timer_id: Option<u64>,
    pub running_timer_cancelled: bool,
    pub raf_queue: Vec<RafEntry>,
    pub next_timer_id: u64,
    pub next_raf_id: u64,
    pub next_fetch_id: u64,
    pub pending_fetches: HashMap<u64, usize>,
    pub pending_fetch_queue: Vec<JsFetchRequest>,
    pub started_at: Instant,
    pub last_real_elapsed_ms: u64,
    pub last_tick_was_real: bool,
    pub logical_now_ms: u64,
    pub unix_epoch_base_ms: f64,
}

impl Default for AsyncScheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl AsyncScheduler {
    pub fn new() -> Self {
        let unix_epoch_base_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64() * 1000.0)
            .unwrap_or(0.0);
        Self {
            timers: Vec::new(),
            running_timer_id: None,
            running_timer_cancelled: false,
            raf_queue: Vec::new(),
            next_timer_id: 1,
            next_raf_id: 1,
            next_fetch_id: 1,
            pending_fetches: HashMap::new(),
            pending_fetch_queue: Vec::new(),
            started_at: Instant::now(),
            last_real_elapsed_ms: 0,
            last_tick_was_real: false,
            logical_now_ms: 0,
            unix_epoch_base_ms,
        }
    }

    #[inline]
    pub fn alloc_fetch_id(&mut self) -> u64 {
        let id = self.next_fetch_id;
        self.next_fetch_id += 1;
        id
    }

    #[inline]
    pub fn has_pending_work(&self, has_microtasks: bool) -> bool {
        has_microtasks
            || !self.timers.is_empty()
            || !self.raf_queue.is_empty()
            || !self.pending_fetches.is_empty()
            || !self.pending_fetch_queue.is_empty()
    }

    pub fn next_wakeup_ms(&self, has_microtasks: bool) -> Option<u64> {
        if has_microtasks {
            return Some(0);
        }
        let mut min_due: Option<u64> = None;
        for t in &self.timers {
            min_due = Some(min_due.map_or(t.due_ms, |m| m.min(t.due_ms)));
        }
        for r in &self.raf_queue {
            min_due = Some(min_due.map_or(r.due_ms, |m| m.min(r.due_ms)));
        }
        let due = min_due?;
        let eff_now = if self.last_tick_was_real {
            let real_elapsed = self.started_at.elapsed().as_millis() as u64;
            let extra = real_elapsed.saturating_sub(self.last_real_elapsed_ms);
            self.logical_now_ms.saturating_add(extra)
        } else {
            self.logical_now_ms
        };
        Some(due.saturating_sub(eff_now))
    }

    pub fn performance_now_ms(&self) -> f64 {
        if self.last_tick_was_real {
            let real_elapsed = self.started_at.elapsed().as_secs_f64() * 1000.0;
            let extra = (real_elapsed - self.last_real_elapsed_ms as f64).max(0.0);
            self.logical_now_ms as f64 + extra
        } else {
            self.logical_now_ms as f64
        }
    }

    pub fn date_now_ms(&self) -> f64 {
        (self.unix_epoch_base_ms + self.performance_now_ms()).floor()
    }

    #[inline]
    fn anchor_real_clock_if_idle(&mut self) {
        if !self.last_tick_was_real && self.timers.is_empty() && self.raf_queue.is_empty() {
            self.last_real_elapsed_ms = self.started_at.elapsed().as_millis() as u64;
        }
    }

    pub fn set_timer(
        &mut self,
        callback: JsValue,
        raw_delay_ms: f64,
        args: Vec<JsValue>,
        is_interval: bool,
    ) -> u64 {
        if self.timers.len() >= MAX_ACTIVE_TIMERS {
            return 0;
        }
        self.anchor_real_clock_if_idle();
        let id = self.next_timer_id;
        self.next_timer_id += 1;
        let clamped_delay = if raw_delay_ms.is_finite() {
            raw_delay_ms.clamp(0.0, 86_400_000.0) as u64
        } else {
            0
        };
        let (delay, interval_ms) = if is_interval {
            let iv = clamped_delay.max(4);
            (iv, Some(iv))
        } else {
            (clamped_delay, None)
        };
        let now = self.effective_schedule_now();
        self.timers.push(TimerEntry {
            id,
            due_ms: now.saturating_add(delay),
            interval_ms,
            callback,
            args,
        });
        id
    }

    pub fn clear_timer(&mut self, id: u64) {
        if id == 0 {
            return;
        }
        if self.running_timer_id == Some(id) {
            self.running_timer_cancelled = true;
        }
        self.timers.retain(|t| t.id != id);
    }

    pub fn request_animation_frame(&mut self, callback: JsValue) -> u64 {
        if self.raf_queue.len() >= MAX_RAF_QUEUE {
            return 0;
        }
        self.anchor_real_clock_if_idle();
        let id = self.next_raf_id;
        self.next_raf_id += 1;
        let now = self.effective_schedule_now();
        self.raf_queue.push(RafEntry {
            id,
            due_ms: now.saturating_add(RAF_FRAME_MS),
            callback,
        });
        id
    }

    pub fn cancel_animation_frame(&mut self, id: u64) {
        self.raf_queue.retain(|r| r.id != id);
    }

    #[inline]
    fn effective_schedule_now(&self) -> u64 {
        if self.last_tick_was_real {
            let real_elapsed = self.started_at.elapsed().as_millis() as u64;
            let extra = real_elapsed.saturating_sub(self.last_real_elapsed_ms);
            self.logical_now_ms.saturating_add(extra)
        } else {
            self.logical_now_ms
        }
    }

    pub fn advance_real_clock(&mut self) {
        let real_elapsed = self.started_at.elapsed().as_millis() as u64;
        let delta = real_elapsed.saturating_sub(self.last_real_elapsed_ms);
        self.last_real_elapsed_ms = real_elapsed;
        self.last_tick_was_real = true;
        self.logical_now_ms = self.logical_now_ms.saturating_add(delta);
    }

    pub fn advance_virtual_clock(&mut self, delta_ms: u64) {
        self.last_real_elapsed_ms = self.started_at.elapsed().as_millis() as u64;
        self.last_tick_was_real = false;
        self.logical_now_ms = self.logical_now_ms.saturating_add(delta_ms);
    }
}

pub fn tick_due_tasks(vm: &mut JsVm, host: &mut HostContext<'_>) -> bool {
    vm.steps = 0;
    vm.drain_microtasks(host);

    let now_ms = vm.scheduler.logical_now_ms;
    let mut fired_timers = 0usize;

    while fired_timers < MAX_TIMERS_PER_TICK {
        let next_pos = vm
            .scheduler
            .timers
            .iter()
            .enumerate()
            .filter(|(_, t)| t.due_ms <= now_ms)
            .min_by_key(|(_, t)| (t.due_ms, t.id))
            .map(|(i, _)| i);
        let Some(pos) = next_pos else {
            break;
        };
        let entry = vm.scheduler.timers.swap_remove(pos);
        vm.scheduler.running_timer_id = Some(entry.id);
        vm.scheduler.running_timer_cancelled = false;
        fired_timers += 1;

        vm.steps = 0;
        if let Err(err) = vm.invoke_callable(&entry.callback, JsValue::Window, &entry.args, host) {
            host.console_logs.push(ConsoleEntry {
                level: ConsoleLevel::Error,
                message: err,
            });
        }
        vm.drain_microtasks(host);

        let was_cancelled = vm.scheduler.running_timer_cancelled;
        vm.scheduler.running_timer_id = None;
        vm.scheduler.running_timer_cancelled = false;
        if let Some(iv) = entry.interval_ms {
            if !was_cancelled {
                let mut next_due = entry.due_ms.saturating_add(iv);
                if fired_timers >= MAX_TIMERS_PER_TICK && next_due <= now_ms {
                    next_due = now_ms.saturating_add(iv);
                }
                vm.scheduler.timers.push(TimerEntry {
                    id: entry.id,
                    due_ms: next_due,
                    interval_ms: Some(iv),
                    callback: entry.callback,
                    args: entry.args,
                });
            }
        }
    }

    // If hit timer execution cap while catching up, push stale interval due times past now_ms.
    if fired_timers >= MAX_TIMERS_PER_TICK {
        for t in &mut vm.scheduler.timers {
            if let Some(iv) = t.interval_ms {
                if t.due_ms <= now_ms {
                    t.due_ms = now_ms.saturating_add(iv);
                }
            }
        }
    }

    // Snapshot due rAF callbacks registered before this frame so rAF inside rAF waits until next frame.
    let mut due_rafs = Vec::new();
    let mut pending_rafs = Vec::with_capacity(vm.scheduler.raf_queue.len());
    for entry in std::mem::take(&mut vm.scheduler.raf_queue) {
        if entry.due_ms <= now_ms && due_rafs.len() < MAX_TIMERS_PER_TICK {
            due_rafs.push(entry);
        } else {
            pending_rafs.push(entry);
        }
    }
    vm.scheduler.raf_queue = pending_rafs;

    for raf in due_rafs {
        vm.steps = 0;
        if let Err(err) = vm.invoke_callable(
            &raf.callback,
            JsValue::Window,
            &[JsValue::Number(now_ms as f64)],
            host,
        ) {
            host.console_logs.push(ConsoleEntry {
                level: ConsoleLevel::Error,
                message: err,
            });
        }
        vm.drain_microtasks(host);
    }

    host.dom_mutated || host.pending_scroll_y.is_some()
}
