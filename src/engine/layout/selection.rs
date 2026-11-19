use super::text::{char_advance, measure_text};
use crate::engine::{DisplayCommand, Rect, TextMatch};

// ============================================================================
// Find-in-Page & Text Drag Selection (UTF-8 / Korean-safe)
// ============================================================================

pub fn find_text_matches_in_display_list(
    commands: &[DisplayCommand],
    query: &str,
) -> Vec<TextMatch> {
    if query.is_empty() {
        return Vec::new();
    }
    let q_lower: Vec<char> = query.chars().flat_map(|c| c.to_lowercase()).collect();
    if q_lower.is_empty() {
        return Vec::new();
    }

    let mut matches = Vec::new();
    let mut fixed_depth = 0usize;

    for cmd in commands {
        match cmd {
            DisplayCommand::PushFixed => fixed_depth += 1,
            DisplayCommand::PopFixed => fixed_depth = fixed_depth.saturating_sub(1),
            DisplayCommand::Text {
                rect,
                text,
                font_size,
                bold,
                ..
            } if fixed_depth == 0 => {
                let mut t_chars: Vec<(usize, usize, char)> = Vec::with_capacity(text.len());
                for (b_idx, ch) in text.char_indices() {
                    let b_end = b_idx + ch.len_utf8();
                    for lc in ch.to_lowercase() {
                        t_chars.push((b_idx, b_end, lc));
                    }
                }
                if t_chars.len() < q_lower.len() {
                    continue;
                }
                let mut i = 0usize;
                while i + q_lower.len() <= t_chars.len() {
                    let mut eq = true;
                    for (k, &qc) in q_lower.iter().enumerate() {
                        if t_chars[i + k].2 != qc {
                            eq = false;
                            break;
                        }
                    }
                    if eq {
                        let start_byte = t_chars[i].0;
                        let end_byte = t_chars[i + q_lower.len() - 1].1;
                        let matched_slice = &text[start_byte..end_byte];
                        let pre_w = measure_text(&text[..start_byte], *font_size, *bold);
                        let sub_w = measure_text(matched_slice, *font_size, *bold);
                        matches.push(TextMatch {
                            rect: Rect::new(rect.x + pre_w, rect.y, sub_w, rect.height),
                            text: matched_slice.to_owned(),
                        });
                        i += q_lower.len();
                    } else {
                        i += 1;
                    }
                }
            }
            _ => {}
        }
    }

    matches
}

pub fn select_text_in_display_list(
    commands: &[DisplayCommand],
    start_doc_x: f32,
    start_doc_y: f32,
    end_doc_x: f32,
    end_doc_y: f32,
) -> (Vec<Rect>, String) {
    let ((ax, ay), (bx, by)) = if start_doc_y < end_doc_y - 2.0
        || ((start_doc_y - end_doc_y).abs() <= 2.0 && start_doc_x <= end_doc_x)
    {
        ((start_doc_x, start_doc_y), (end_doc_x, end_doc_y))
    } else {
        ((end_doc_x, end_doc_y), (start_doc_x, start_doc_y))
    };

    if (ax - bx).abs() < 1.0 && (ay - by).abs() < 1.0 {
        return (Vec::new(), String::new());
    }

    struct TextItem<'a> {
        rect: Rect,
        text: &'a str,
        font_size: f32,
        bold: bool,
    }

    let mut items = Vec::new();
    let mut fixed_depth = 0usize;
    for cmd in commands {
        match cmd {
            DisplayCommand::PushFixed => fixed_depth += 1,
            DisplayCommand::PopFixed => fixed_depth = fixed_depth.saturating_sub(1),
            DisplayCommand::Text {
                rect,
                text,
                font_size,
                bold,
                ..
            } if fixed_depth == 0
                && !text.is_empty()
                && rect.y + rect.height >= ay
                && rect.y <= by =>
            {
                items.push(TextItem {
                    rect: *rect,
                    text,
                    font_size: *font_size,
                    bold: *bold,
                });
            }
            _ => {}
        }
    }

    items.sort_by(|u, v| {
        let dy = u.rect.y - v.rect.y;
        if dy.abs() <= 4.0 {
            u.rect.x.total_cmp(&v.rect.x)
        } else {
            u.rect.y.total_cmp(&v.rect.y)
        }
    });

    let mut rects = Vec::new();
    let mut out_text = String::new();
    let mut last_line_y: Option<f32> = None;

    for item in items {
        let r = item.rect;
        let same_line_drag = (ay - by).abs() <= r.height * 0.65;
        let start_on_line = ay >= r.y - 2.0 && ay <= r.y + r.height + 2.0;
        let end_on_line = by >= r.y - 2.0 && by <= r.y + r.height + 2.0;

        let (sel_x0, sel_x1) = if same_line_drag || (start_on_line && end_on_line) {
            (ax.min(bx), ax.max(bx))
        } else if start_on_line {
            (ax, f32::INFINITY)
        } else if end_on_line {
            (f32::NEG_INFINITY, bx)
        } else {
            (f32::NEG_INFINITY, f32::INFINITY)
        };

        let mut pen_x = r.x;
        let mut byte_start: Option<usize> = None;
        let mut byte_end = 0usize;
        let mut x_start = pen_x;
        let mut x_end = pen_x;

        for (b_idx, ch) in item.text.char_indices() {
            let adv = char_advance(ch, item.font_size, item.bold);
            let cx = pen_x + adv * 0.5;
            if cx >= sel_x0 && cx <= sel_x1 {
                if byte_start.is_none() {
                    byte_start = Some(b_idx);
                    x_start = pen_x;
                }
                byte_end = b_idx + ch.len_utf8();
                x_end = pen_x + adv;
            }
            pen_x += adv;
        }

        if let Some(bs) = byte_start {
            if byte_end > bs && x_end > x_start {
                if let Some(prev_y) = last_line_y {
                    if (r.y - prev_y).abs() > 4.0 {
                        out_text.push('\n');
                    } else if !out_text.ends_with(' ') {
                        out_text.push(' ');
                    }
                }
                last_line_y = Some(r.y);
                out_text.push_str(&item.text[bs..byte_end]);
                rects.push(Rect::new(x_start, r.y, x_end - x_start, r.height));
            }
        }
    }

    (rects, out_text)
}
