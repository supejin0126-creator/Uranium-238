use crate::engine::{Color, DisplayCommand, DomInspectNode, Rect};

use super::{BrowserShell, ShellAction, STATUS_BAR_HEIGHT};

pub(super) const DEVTOOLS_HEADER_H: f32 = 30.0;
const DEVTOOLS_ROW_H: f32 = 20.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevToolsTab {
    Elements,
    Network,
    Storage,
    Console,
}

#[derive(Debug, Clone)]
pub struct DevToolsState {
    pub open: bool,
    pub active_tab: DevToolsTab,
    pub selected_node: Option<usize>,
    pub dom_scroll_rows: usize,
    pub network_scroll_rows: usize,
    pub console_scroll_rows: usize,
    pub console_input: String,
    pub console_focused: bool,
    pub console_results: Vec<(String, Result<String, String>)>,
}

impl Default for DevToolsState {
    fn default() -> Self {
        Self {
            open: false,
            active_tab: DevToolsTab::Elements,
            selected_node: None,
            dom_scroll_rows: 0,
            network_scroll_rows: 0,
            console_scroll_rows: 0,
            console_input: String::new(),
            console_focused: false,
            console_results: Vec::new(),
        }
    }
}

struct DevToolsLayout {
    panel: Rect,
    tab_elements: Rect,
    tab_network: Rect,
    tab_storage: Rect,
    tab_console: Rect,
    close_btn: Rect,
    clear_cookies_btn: Option<Rect>,
    clear_history_btn: Option<Rect>,
    clear_storage_btn: Option<Rect>,
}

impl BrowserShell {
    /// Returns the docked DevTools panel rectangle on the right when open.
    pub fn devtools_panel_rect(&self) -> Option<Rect> {
        if !self.devtools.open {
            return None;
        }
        let top = self.chrome_top_height();
        let panel_w = (self.viewport_w * 0.34).clamp(280.0, 440.0);
        let h = (self.viewport_h - top - STATUS_BAR_HEIGHT).max(80.0);
        Some(Rect::new(self.viewport_w - panel_w, top, panel_w, h))
    }

    pub fn toggle_devtools(&mut self) -> ShellAction {
        self.devtools.open = !self.devtools.open;
        if self.devtools.open && self.devtools.selected_node.is_none() {
            let tree = self.active().doc.inspect_dom_tree();
            if let Some(first) = tree.first() {
                self.devtools.selected_node = Some(first.node_id);
            }
        }
        self.relayout_active_for_viewport_change();
        ShellAction::Redraw
    }

    pub fn open_devtools_on_node(&mut self, node_id: Option<usize>) {
        self.devtools.open = true;
        self.devtools.active_tab = DevToolsTab::Elements;
        let tree = self.active().doc.inspect_dom_tree();
        let resolved = node_id.or_else(|| tree.first().map(|n| n.node_id));
        self.devtools.selected_node = resolved;
        if let Some(nid) = resolved {
            if let Some(pos) = tree.iter().position(|n| n.node_id == nid) {
                self.devtools.dom_scroll_rows = pos.saturating_sub(4);
            }
        }
        self.relayout_active_for_viewport_change();
    }

    pub(super) fn handle_devtools_click(&mut self, x: f32, y: f32) -> ShellAction {
        let Some(layout) = self.compute_devtools_layout() else {
            return ShellAction::None;
        };
        if layout.close_btn.contains(x, y) {
            self.devtools.open = false;
            self.devtools.console_focused = false;
            self.relayout_active_for_viewport_change();
            return ShellAction::Redraw;
        }
        if layout.tab_elements.contains(x, y) {
            self.devtools.active_tab = DevToolsTab::Elements;
            self.devtools.console_focused = false;
            return ShellAction::Redraw;
        }
        if layout.tab_network.contains(x, y) {
            self.devtools.active_tab = DevToolsTab::Network;
            self.devtools.console_focused = false;
            return ShellAction::Redraw;
        }
        if layout.tab_storage.contains(x, y) {
            self.devtools.active_tab = DevToolsTab::Storage;
            self.devtools.console_focused = false;
            return ShellAction::Redraw;
        }
        if layout.tab_console.contains(x, y) {
            self.devtools.active_tab = DevToolsTab::Console;
            self.devtools.console_focused = true;
            self.tabs[self.active_tab].doc.focus_node(None);
            return ShellAction::Redraw;
        }

        let body_rect = Rect::new(
            layout.panel.x + 1.0,
            layout.panel.y + DEVTOOLS_HEADER_H,
            (layout.panel.width - 2.0).max(10.0),
            (layout.panel.height - DEVTOOLS_HEADER_H).max(10.0),
        );
        match self.devtools.active_tab {
            DevToolsTab::Elements => {
                let (tree_rect, _) = elements_split_rects(layout.panel);
                if tree_rect.contains(x, y) {
                    let header_offset = 22.0;
                    if y >= tree_rect.y + header_offset {
                        let row_idx = ((y - tree_rect.y - header_offset) / DEVTOOLS_ROW_H).floor()
                            as usize
                            + self.devtools.dom_scroll_rows;
                        let tree = self.active().doc.inspect_dom_tree();
                        if let Some(node) = tree.get(row_idx) {
                            self.devtools.selected_node = Some(node.node_id);
                            return ShellAction::Redraw;
                        }
                    }
                }
            }
            DevToolsTab::Storage => {
                if let Some(res) = self.handle_devtools_storage_action(
                    layout.clear_cookies_btn,
                    layout.clear_history_btn,
                    layout.clear_storage_btn,
                    x,
                    y,
                ) {
                    return res;
                }
            }
            DevToolsTab::Console => {
                return self.handle_devtools_console_click(body_rect, x, y);
            }
            DevToolsTab::Network => {}
        }
        ShellAction::Redraw
    }

    pub(super) fn handle_devtools_scroll(&mut self, delta_y_px: f32) -> ShellAction {
        let step: isize = if delta_y_px < 0.0 { 2 } else { -2 };
        match self.devtools.active_tab {
            DevToolsTab::Elements => {
                let total = self.active().doc.inspect_dom_tree().len();
                let max_off = total.saturating_sub(6);
                let next = (self.devtools.dom_scroll_rows as isize + step)
                    .clamp(0, max_off as isize) as usize;
                if next != self.devtools.dom_scroll_rows {
                    self.devtools.dom_scroll_rows = next;
                    return ShellAction::Redraw;
                }
            }
            DevToolsTab::Network => {
                let total = self.network_log.len();
                let max_off = total.saturating_sub(6);
                let next = (self.devtools.network_scroll_rows as isize + step)
                    .clamp(0, max_off as isize) as usize;
                if next != self.devtools.network_scroll_rows {
                    self.devtools.network_scroll_rows = next;
                    return ShellAction::Redraw;
                }
            }
            DevToolsTab::Console => {
                return self.handle_devtools_console_scroll(step);
            }
            DevToolsTab::Storage => {}
        }
        ShellAction::None
    }

    pub(super) fn append_devtools_highlight(&self, cmds: &mut Vec<DisplayCommand>) {
        if !self.devtools.open || self.devtools.active_tab != DevToolsTab::Elements {
            return;
        }
        let Some(node_id) = self.devtools.selected_node else {
            return;
        };
        let tab = self.active();
        let Some(info) = tab.doc.inspect_node(node_id) else {
            return;
        };
        let pv = self.page_viewport_rect();
        let z = tab.zoom;
        let scroll = if tab.doc.is_node_fixed(node_id) {
            0.0
        } else {
            tab.scroll_y
        };

        let margin_box = Rect::new(
            info.rect.x - info.margin[3],
            info.rect.y - info.margin[0],
            info.rect.width + info.margin[1] + info.margin[3],
            info.rect.height + info.margin[0] + info.margin[2],
        );

        let map = |r: Rect| {
            Rect::new(
                pv.x + r.x * z,
                pv.y + (r.y - scroll) * z,
                r.width * z,
                r.height * z,
            )
        };

        cmds.push(DisplayCommand::PushClip { rect: pv });
        let m_screen = map(margin_box);
        if m_screen.width > 0.0 && m_screen.height > 0.0 {
            cmds.push(DisplayCommand::SolidRect {
                rect: m_screen,
                color: Color::rgba(249, 115, 22, 65),
                border_radius: 0.0,
            });
        }
        let b_screen = map(info.rect);
        if b_screen.width > 0.0 && b_screen.height > 0.0 {
            cmds.push(DisplayCommand::SolidRect {
                rect: b_screen,
                color: Color::rgba(16, 185, 129, 75),
                border_radius: 0.0,
            });
        }
        let c_screen = map(info.content_rect);
        if c_screen.width > 0.0 && c_screen.height > 0.0 {
            cmds.push(DisplayCommand::SolidRect {
                rect: c_screen,
                color: Color::rgba(56, 189, 248, 95),
                border_radius: 0.0,
            });
            cmds.push(DisplayCommand::Border {
                rect: b_screen,
                width: 1.5,
                color: Color::rgb(56, 189, 248),
            });
        }
        cmds.push(DisplayCommand::PopClip);
    }

    pub(super) fn append_devtools_panel(&self, cmds: &mut Vec<DisplayCommand>) {
        let Some(layout) = self.compute_devtools_layout() else {
            return;
        };
        let panel = layout.panel;
        cmds.push(DisplayCommand::SolidRect {
            rect: panel,
            color: Color::rgb(15, 23, 42),
            border_radius: 0.0,
        });
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(panel.x, panel.y, 1.0, panel.height),
            color: Color::rgb(51, 65, 85),
            border_radius: 0.0,
        });
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(panel.x, panel.y, panel.width, DEVTOOLS_HEADER_H),
            color: Color::rgb(24, 34, 53),
            border_radius: 0.0,
        });

        draw_tab_btn(
            cmds,
            layout.tab_elements,
            "Elements",
            self.devtools.active_tab == DevToolsTab::Elements,
        );
        draw_tab_btn(
            cmds,
            layout.tab_network,
            "Network",
            self.devtools.active_tab == DevToolsTab::Network,
        );
        draw_tab_btn(
            cmds,
            layout.tab_storage,
            "Storage",
            self.devtools.active_tab == DevToolsTab::Storage,
        );
        draw_tab_btn(
            cmds,
            layout.tab_console,
            "Console",
            self.devtools.active_tab == DevToolsTab::Console,
        );
        draw_tab_btn(cmds, layout.close_btn, "x", false);

        let body_rect = Rect::new(
            panel.x + 1.0,
            panel.y + DEVTOOLS_HEADER_H,
            (panel.width - 2.0).max(10.0),
            (panel.height - DEVTOOLS_HEADER_H).max(10.0),
        );
        cmds.push(DisplayCommand::PushClip { rect: body_rect });
        match self.devtools.active_tab {
            DevToolsTab::Elements => self.append_devtools_elements(cmds, panel),
            DevToolsTab::Network => self.append_devtools_network(cmds, body_rect),
            DevToolsTab::Storage => self.append_devtools_storage(cmds, &layout),
            DevToolsTab::Console => self.append_devtools_console_panel(cmds, body_rect),
        }
        cmds.push(DisplayCommand::PopClip);
    }

    fn append_devtools_elements(&self, cmds: &mut Vec<DisplayCommand>, panel: Rect) {
        let (tree_rect, detail_rect) = elements_split_rects(panel);
        let tab = self.active();
        let tree: Vec<DomInspectNode> = tab.doc.inspect_dom_tree();

        cmds.push(DisplayCommand::Text {
            rect: Rect::new(tree_rect.x + 8.0, tree_rect.y + 4.0, tree_rect.width - 16.0, 16.0),
            text: format!(
                "DOM Tree ({} rows / {} total nodes)",
                tree.len(),
                tab.doc.dom_node_count()
            ),
            color: Color::rgb(148, 163, 184),
            font_size: 11.5,
            bold: true,
        });

        let start = self.devtools.dom_scroll_rows.min(tree.len());
        let avail_rows = ((tree_rect.height - 24.0) / DEVTOOLS_ROW_H).floor().max(1.0) as usize;
        for (i, node) in tree.iter().skip(start).take(avail_rows).enumerate() {
            let ry = tree_rect.y + 22.0 + i as f32 * DEVTOOLS_ROW_H;
            let is_sel = self.devtools.selected_node == Some(node.node_id);
            if is_sel {
                cmds.push(DisplayCommand::SolidRect {
                    rect: Rect::new(tree_rect.x + 4.0, ry, tree_rect.width - 8.0, DEVTOOLS_ROW_H),
                    color: Color::rgb(30, 58, 138),
                    border_radius: 4.0,
                });
            }
            let indent = (node.depth.min(10) as f32) * 10.0;
            cmds.push(DisplayCommand::Text {
                rect: Rect::new(
                    tree_rect.x + 8.0 + indent,
                    ry + 2.0,
                    (tree_rect.width - 16.0 - indent).max(20.0),
                    16.0,
                ),
                text: truncate_chars(&node.label, 44),
                color: if is_sel {
                    Color::rgb(248, 250, 252)
                } else {
                    Color::rgb(203, 213, 225)
                },
                font_size: 11.5,
                bold: is_sel,
            });
        }

        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(detail_rect.x, detail_rect.y, detail_rect.width, 1.0),
            color: Color::rgb(51, 65, 85),
            border_radius: 0.0,
        });

        let mut dy = detail_rect.y + 6.0;
        if let Some(nid) = self.devtools.selected_node {
            if let Some(info) = tab.doc.inspect_node(nid) {
                let id_part = info
                    .id
                    .as_deref()
                    .map(|s| format!("#{s}"))
                    .unwrap_or_default();
                let cls_part = if info.classes.is_empty() {
                    String::new()
                } else {
                    format!(".{}", info.classes.join("."))
                };
                cmds.push(DisplayCommand::Text {
                    rect: Rect::new(detail_rect.x + 8.0, dy, detail_rect.width - 16.0, 18.0),
                    text: truncate_chars(&format!("<{}>{id_part}{cls_part}", info.tag), 48),
                    color: Color::rgb(56, 189, 248),
                    font_size: 12.5,
                    bold: true,
                });
                dy += 20.0;

                cmds.push(DisplayCommand::SolidRect {
                    rect: Rect::new(detail_rect.x + 8.0, dy, detail_rect.width - 16.0, 56.0),
                    color: Color::rgb(20, 30, 48),
                    border_radius: 5.0,
                });
                let box_summary = format!(
                    "Box {:.0}x{:.0} @ ({:.0}, {:.0})\nMargin [{:.0},{:.0},{:.0},{:.0}] Pad [{:.0},{:.0},{:.0},{:.0}]",
                    info.rect.width,
                    info.rect.height,
                    info.rect.x,
                    info.rect.y,
                    info.margin[0],
                    info.margin[1],
                    info.margin[2],
                    info.margin[3],
                    info.padding[0],
                    info.padding[1],
                    info.padding[2],
                    info.padding[3],
                );
                for (li, line) in box_summary.lines().enumerate() {
                    cmds.push(DisplayCommand::Text {
                        rect: Rect::new(
                            detail_rect.x + 14.0,
                            dy + 6.0 + li as f32 * 18.0,
                            detail_rect.width - 28.0,
                            16.0,
                        ),
                        text: line.to_string(),
                        color: Color::rgb(226, 232, 240),
                        font_size: 11.0,
                        bold: false,
                    });
                }
                dy += 62.0;

                cmds.push(DisplayCommand::Text {
                    rect: Rect::new(detail_rect.x + 8.0, dy, detail_rect.width - 16.0, 16.0),
                    text: "Computed Styles".to_string(),
                    color: Color::rgb(148, 163, 184),
                    font_size: 11.5,
                    bold: true,
                });
                dy += 18.0;
                for (prop, val) in &info.computed_styles {
                    if dy + 16.0 > detail_rect.y + detail_rect.height {
                        break;
                    }
                    cmds.push(DisplayCommand::Text {
                        rect: Rect::new(detail_rect.x + 10.0, dy, detail_rect.width - 20.0, 16.0),
                        text: truncate_chars(&format!("{prop}: {val}"), 46),
                        color: Color::rgb(167, 243, 208),
                        font_size: 11.0,
                        bold: false,
                    });
                    dy += 16.0;
                }
                return;
            }
        }
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(detail_rect.x + 8.0, dy, detail_rect.width - 16.0, 18.0),
            text: "Select a DOM node or right-click -> Inspect Element".to_string(),
            color: Color::rgb(148, 163, 184),
            font_size: 11.5,
            bold: false,
        });
    }

    fn append_devtools_network(&self, cmds: &mut Vec<DisplayCommand>, area: Rect) {
        let m = self.active().doc.metrics();
        let zoom_pct = (self.active().zoom * 100.0).round() as i32;
        let summary = format!(
            "Pipeline: {}us (HTML {} | CSS {} | Style {} | Layout {} | DL {}) · GPU {}us · Zoom {}%",
            m.total_us,
            m.html_parse_us,
            m.css_parse_us,
            m.style_us,
            m.layout_us,
            m.display_list_us,
            self.gpu_last_frame_us,
            zoom_pct,
        );
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(area.x + 8.0, area.y + 8.0, area.width - 16.0, 18.0),
            text: truncate_chars(&summary, 58),
            color: Color::rgb(56, 189, 248),
            font_size: 11.0,
            bold: true,
        });
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(area.x + 8.0, area.y + 28.0, area.width - 16.0, 16.0),
            text: format!("Requests ({} logged)", self.network_log.len()),
            color: Color::rgb(148, 163, 184),
            font_size: 11.5,
            bold: true,
        });

        let mut y = area.y + 48.0;
        let start = self.devtools.network_scroll_rows.min(self.network_log.len());
        for entry in self.network_log.iter().skip(start) {
            if y + 18.0 > area.y + area.height {
                break;
            }
            let status_col = if entry.status >= 400 || entry.error.is_some() {
                Color::rgb(248, 113, 113)
            } else {
                Color::rgb(167, 243, 208)
            };
            let line = format!(
                "{} {} [{}] {}B {}us {}",
                entry.method,
                entry.status,
                entry.kind,
                entry.bytes,
                entry.fetch_us,
                entry.url
            );
            cmds.push(DisplayCommand::Text {
                rect: Rect::new(area.x + 8.0, y, area.width - 16.0, 16.0),
                text: truncate_chars(&line, 52),
                color: status_col,
                font_size: 11.0,
                bold: false,
            });
            y += 18.0;
        }
    }

    fn append_devtools_storage(&self, cmds: &mut Vec<DisplayCommand>, layout: &DevToolsLayout) {
        self.append_devtools_storage_panel(
            cmds,
            layout.panel,
            layout.clear_cookies_btn,
            layout.clear_history_btn,
            layout.clear_storage_btn,
        );
    }

    fn compute_devtools_layout(&self) -> Option<DevToolsLayout> {
        let panel = self.devtools_panel_rect()?;
        let tab_w = ((panel.width - 44.0) / 4.0).clamp(58.0, 66.0);
        let gap = 3.0;
        let ty = panel.y + 4.0;
        let th = DEVTOOLS_HEADER_H - 8.0;
        let tab_elements = Rect::new(panel.x + 6.0, ty, tab_w, th);
        let tab_network = Rect::new(tab_elements.x + tab_w + gap, ty, tab_w, th);
        let tab_storage = Rect::new(tab_network.x + tab_w + gap, ty, tab_w, th);
        let tab_console = Rect::new(tab_storage.x + tab_w + gap, ty, tab_w, th);
        let close_btn = Rect::new(panel.x + panel.width - 26.0, ty, 20.0, th);

        let (clear_cookies_btn, clear_history_btn, clear_storage_btn) =
            if self.devtools.active_tab == DevToolsTab::Storage {
                self.compute_devtools_storage_buttons(panel)
            } else {
                (None, None, None)
            };

        Some(DevToolsLayout {
            panel,
            tab_elements,
            tab_network,
            tab_storage,
            tab_console,
            close_btn,
            clear_cookies_btn,
            clear_history_btn,
            clear_storage_btn,
        })
    }
}

fn elements_split_rects(panel: Rect) -> (Rect, Rect) {
    let body_y = panel.y + DEVTOOLS_HEADER_H;
    let body_h = (panel.height - DEVTOOLS_HEADER_H).max(40.0);
    let tree_h = (body_h * 0.54).max(80.0);
    let tree = Rect::new(panel.x + 1.0, body_y, panel.width - 2.0, tree_h);
    let detail = Rect::new(
        panel.x + 1.0,
        body_y + tree_h,
        panel.width - 2.0,
        (body_h - tree_h).max(20.0),
    );
    (tree, detail)
}

pub(super) fn draw_tab_btn(cmds: &mut Vec<DisplayCommand>, rect: Rect, label: &str, active: bool) {
    cmds.push(DisplayCommand::SolidRect {
        rect,
        color: if active {
            Color::rgb(37, 99, 235)
        } else {
            Color::rgb(51, 65, 85)
        },
        border_radius: 4.0,
    });
    cmds.push(DisplayCommand::Text {
        rect: Rect::new(rect.x + 6.0, rect.y + 3.0, rect.width - 10.0, rect.height - 4.0),
        text: label.to_string(),
        color: Color::rgb(248, 250, 252),
        font_size: 11.5,
        bold: active,
    });
}

pub(super) fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}
