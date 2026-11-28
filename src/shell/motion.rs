use std::time::Instant;

use super::{BrowserShell, ShellAction, TabState, MAX_ZOOM, MIN_ZOOM};

impl TabState {
    #[inline]
    pub(super) fn clear_smooth_scroll(&mut self) {
        self.smooth_scroll_target_y = None;
        self.last_smooth_scroll_at = None;
    }
}

impl BrowserShell {
    /// Initiates 60fps eased wheel scrolling on the active tab (DevTools and inner scrollables stay instant).
    pub fn scroll_smooth_by(&mut self, x: f32, y: f32, delta_y_px: f32) -> ShellAction {
        self.last_mouse_pos = (x, y);
        if self
            .devtools_panel_rect()
            .is_some_and(|panel| panel.contains(x, y))
        {
            return self.handle_devtools_scroll(delta_y_px);
        }

        let z = self.active().zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if let Some((vp_x, vp_y)) = self.screen_to_page_coords(x, y) {
            let tab = &mut self.tabs[self.active_tab];
            if tab
                .doc
                .scroll_element_at(vp_x, vp_y, tab.scroll_y, -delta_y_px / z)
            {
                tab.clear_smooth_scroll();
                return ShellAction::Redraw;
            }
        }

        let (_, lh) = self.layout_dimensions_for(z);
        let tab = &mut self.tabs[self.active_tab];
        let max_scroll = (tab.doc.content_height() - lh).max(0.0);
        let base_y = tab.smooth_scroll_target_y.unwrap_or(tab.scroll_y);
        let target = (base_y - delta_y_px / z).clamp(0.0, max_scroll);
        if (target - tab.scroll_y).abs() <= 0.25 {
            tab.clear_smooth_scroll();
            return ShellAction::None;
        }

        tab.smooth_scroll_target_y = Some(target);
        tab.last_smooth_scroll_at = Some(Instant::now());
        // Apply a small first-frame impulse so wheel scrolling reacts immediately on the first paint.
        let step = (target - tab.scroll_y) * 0.20;
        tab.scroll_y = (tab.scroll_y + step).clamp(0.0, max_scroll);
        if (target - tab.scroll_y).abs() <= 0.5 {
            tab.scroll_y = target;
            tab.clear_smooth_scroll();
        }
        self.sync_active_viewport_scroll();
        ShellAction::Redraw
    }

    /// Advances active tab smooth scroll by `dt_ms` using exponential easing; returns `true` if `scroll_y` moved.
    pub fn tick_smooth_scroll(&mut self, dt_ms: u64) -> bool {
        let z = self.active().zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let (_, lh) = self.layout_dimensions_for(z);
        let tab = &mut self.tabs[self.active_tab];
        let Some(raw_target) = tab.smooth_scroll_target_y else {
            return false;
        };
        let max_scroll = (tab.doc.content_height() - lh).max(0.0);
        let target = raw_target.clamp(0.0, max_scroll);
        let diff = target - tab.scroll_y;
        if diff.abs() <= 0.5 {
            let moved = (tab.scroll_y - target).abs() > 0.01;
            tab.scroll_y = target;
            tab.clear_smooth_scroll();
            self.sync_active_viewport_scroll();
            return moved;
        }

        let dt = (dt_ms as f32).clamp(1.0, 100.0);
        let factor = 1.0 - (-0.015 * dt).exp();
        let next = tab.scroll_y + diff * factor;
        if (target - next).abs() <= 0.5 {
            tab.scroll_y = target;
            tab.clear_smooth_scroll();
        } else {
            tab.scroll_y = next.clamp(0.0, max_scroll);
            tab.last_smooth_scroll_at = Some(Instant::now());
        }
        self.sync_active_viewport_scroll();
        true
    }

    /// Unified 60fps wakeup timer combining pending JS timers/fetches, CSS transitions/@keyframes, and smooth scroll.
    pub fn next_frame_wakeup_ms(&self) -> Option<u64> {
        if !self.sync_pending_js_fetches.is_empty() {
            return Some(0);
        }
        let mut min_ms = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.next_frame_wakeup_ms())
            .min();
        if self.active().smooth_scroll_target_y.is_some() {
            let rem = self
                .active()
                .last_smooth_scroll_at
                .map(|t| 16u64.saturating_sub(t.elapsed().as_millis() as u64))
                .unwrap_or(0);
            min_ms = Some(min_ms.map_or(rem, |m| m.min(rem)));
        }
        if let Some(toast_ms) = self.remaining_toast_ms() {
            min_ms = Some(min_ms.map_or(toast_ms, |m| m.min(toast_ms)));
        }
        min_ms
    }

    /// Runs real-time CSS transitions/@keyframes, smooth wheel scroll, and JS timers across tabs.
    pub fn poll_frame_ticks(&mut self) -> ShellAction {
        let mut scroll_changed = false;
        if self.active().smooth_scroll_target_y.is_some() {
            let dt_opt = match self.active().last_smooth_scroll_at {
                Some(last_at) => {
                    let elapsed = last_at.elapsed().as_millis() as u64;
                    (elapsed >= 15).then(|| elapsed.min(50))
                }
                None => Some(16),
            };
            if let Some(dt_ms) = dt_opt {
                scroll_changed = self.tick_smooth_scroll(dt_ms);
            }
        }
        let toast_expired = self.expire_toast_if_elapsed();
        let frame_action = self.poll_tabs_with_mode(true);
        if scroll_changed || toast_expired || frame_action == ShellAction::Redraw {
            ShellAction::Redraw
        } else {
            ShellAction::None
        }
    }

    /// Deterministically advances virtual CSS animation + JS + smooth-scroll clocks for tests without sleeping.
    pub fn pump_frame_advance(&mut self, advance_ms: u64) -> bool {
        let scroll_changed = if advance_ms > 0 && self.active().smooth_scroll_target_y.is_some() {
            self.tick_smooth_scroll(advance_ms)
        } else {
            false
        };
        self.pump_loop_with_mode(advance_ms, true) || scroll_changed
    }
}
