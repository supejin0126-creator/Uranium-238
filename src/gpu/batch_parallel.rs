use std::collections::HashMap;
use std::sync::Arc;
use std::thread;

use crate::engine::DisplayCommand;
use crate::font::{FontAtlas, GlyphQuad};

use super::batch::{
    advance_clip_scissor, command_visible_slot, flush_batch, push_non_text_quad,
    rect_to_physical_scissor, BatchBuffer, ClipState, DrawBatch, QuadInstance, ViewportMetrics,
};
use super::transform::{advance_transform_stack, make_quad, IDENTITY_XFORM};

pub(super) const PARALLEL_BATCH_THRESHOLD: usize = 2048;

#[derive(Clone, Copy)]
struct PreparedCmd {
    cmd_idx: usize,
    scissor: [u32; 4],
    clip: ClipState,
    alpha: f32,
    xform: [f32; 6],
    image_slot: Option<usize>,
    font_fam_idx: u16,
}

impl BatchBuffer {
    /// Parallelizes large `DisplayCommand` streams (`>= PARALLEL_BATCH_THRESHOLD`) via `std::thread::scope`.
    /// Returns `false` (falling back to sequential) on single-core systems or if a glyph atlas overflow resets UVs.
    pub(super) fn try_build_parallel(
        &mut self,
        commands: &[DisplayCommand],
        font_atlas: &mut FontAtlas,
        viewport: ViewportMetrics,
        image_slots: Option<&HashMap<String, usize>>,
    ) -> bool {
        let workers = thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(8);
        if workers <= 1 || commands.len() < PARALLEL_BATCH_THRESHOLD {
            return false;
        }

        let root_clip = ClipState {
            rect: crate::engine::Rect::new(0.0, 0.0, viewport.logical_w, viewport.logical_h),
            rounded: None,
        };
        let mut clip_stack = vec![root_clip];
        let mut opacity_stack = vec![1.0f32];
        let mut transform_stack = vec![IDENTITY_XFORM];
        let mut font_families: Vec<Arc<str>> = Vec::new();
        let mut font_family_stack: Vec<u16> = Vec::new();
        let mut cur_scissor = rect_to_physical_scissor(
            root_clip.rect,
            viewport.phys_w,
            viewport.phys_h,
            viewport.scale_factor,
        );

        let resets_before = font_atlas.reset_count();
        let mut prepared = Vec::with_capacity(commands.len().min(4096));

        for (cmd_idx, cmd) in commands.iter().enumerate() {
            match cmd {
                DisplayCommand::PushFixed | DisplayCommand::PopFixed => {}
                DisplayCommand::PushTransform { .. } | DisplayCommand::PopTransform => {
                    advance_transform_stack(&mut transform_stack, cmd);
                }
                DisplayCommand::PushClip { .. }
                | DisplayCommand::PushRoundedClip { .. }
                | DisplayCommand::PopClip => {
                    let xform = *transform_stack.last().unwrap_or(&IDENTITY_XFORM);
                    cur_scissor =
                        advance_clip_scissor(&mut clip_stack, cmd, root_clip, viewport, xform);
                }
                DisplayCommand::PushOpacity { opacity } => {
                    let parent = *opacity_stack.last().unwrap_or(&1.0);
                    opacity_stack.push((parent * opacity.clamp(0.0, 1.0)).clamp(0.0, 1.0));
                }
                DisplayCommand::PopOpacity => {
                    if opacity_stack.len() > 1 {
                        opacity_stack.pop();
                    }
                }
                DisplayCommand::PushFontFamily { family } => {
                    let idx = if let Some(pos) = font_families.iter().position(|f| f == family) {
                        pos + 1
                    } else if font_families.len() < u16::MAX as usize {
                        font_families.push(Arc::clone(family));
                        font_families.len()
                    } else {
                        return false;
                    };
                    font_family_stack.push(idx as u16);
                }
                DisplayCommand::PopFontFamily => {
                    font_family_stack.pop();
                }
                _ => {
                    let alpha = *opacity_stack.last().unwrap_or(&1.0);
                    if alpha <= 0.001 || cur_scissor[2] == 0 || cur_scissor[3] == 0 {
                        continue;
                    }
                    let clip = *clip_stack.last().unwrap_or(&root_clip);
                    let xform = *transform_stack.last().unwrap_or(&IDENTITY_XFORM);
                    let font_fam_idx = font_family_stack.last().copied().unwrap_or(0);
                    if let Some(image_slot) = command_visible_slot(cmd, &clip, xform, image_slots) {
                        if let DisplayCommand::Text {
                            text,
                            font_size,
                            bold,
                            ..
                        } = cmd
                        {
                            let fam = font_fam_idx
                                .checked_sub(1)
                                .and_then(|i| font_families.get(i as usize))
                                .map(Arc::as_ref);
                            font_atlas.prewarm_text_run_with_family(
                                text,
                                *font_size,
                                *bold,
                                viewport.scale_factor,
                                fam,
                            );
                            if font_atlas.reset_count() != resets_before {
                                return false;
                            }
                        }
                        prepared.push(PreparedCmd {
                            cmd_idx,
                            scissor: cur_scissor,
                            clip,
                            alpha,
                            xform,
                            image_slot,
                            font_fam_idx,
                        });
                    }
                }
            }
        }

        if prepared.len() < 512 {
            // Almost everything was culled offscreen; emit directly on current thread without spawning.
            emit_prepared_slice(
                &prepared,
                commands,
                font_atlas,
                viewport.scale_factor,
                image_slots,
                &font_families,
                &mut self.instances,
                &mut self.batches,
                &mut self.glyph_scratch,
            );
            return true;
        }

        let chunk_size = prepared.len().div_ceil(workers);
        let font_ref: &FontAtlas = font_atlas;
        let font_fams_ref: &[Arc<str>] = &font_families;
        let scale_factor = viewport.scale_factor;

        let chunk_results: Vec<(Vec<QuadInstance>, Vec<DrawBatch>)> = thread::scope(|s| {
            let mut handles = Vec::with_capacity(workers);
            for chunk in prepared.chunks(chunk_size) {
                handles.push(s.spawn(move || {
                    let mut local_instances = Vec::with_capacity(chunk.len() * 2);
                    let mut local_batches = Vec::with_capacity(16);
                    let mut local_glyphs = Vec::with_capacity(128);
                    emit_prepared_slice(
                        chunk,
                        commands,
                        font_ref,
                        scale_factor,
                        image_slots,
                        font_fams_ref,
                        &mut local_instances,
                        &mut local_batches,
                        &mut local_glyphs,
                    );
                    (local_instances, local_batches)
                }));
            }
            handles
                .into_iter()
                .map(|h| h.join().expect("batch worker thread panicked"))
                .collect()
        });

        let total_instances: usize = chunk_results.iter().map(|(ins, _)| ins.len()).sum();
        self.instances.reserve(total_instances);
        for (mut local_ins, local_batches) in chunk_results {
            let offset = self.instances.len() as u32;
            self.instances.append(&mut local_ins);
            for mut b in local_batches {
                b.start += offset;
                b.end += offset;
                if let Some(prev) = self.batches.last_mut() {
                    if prev.scissor == b.scissor
                        && prev.image_slot == b.image_slot
                        && prev.end == b.start
                    {
                        prev.end = b.end;
                        continue;
                    }
                }
                self.batches.push(b);
            }
        }
        true
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_prepared_slice(
    items: &[PreparedCmd],
    commands: &[DisplayCommand],
    font_atlas: &FontAtlas,
    scale_factor: f32,
    image_slots: Option<&HashMap<String, usize>>,
    font_families: &[Arc<str>],
    instances: &mut Vec<QuadInstance>,
    batches: &mut Vec<DrawBatch>,
    glyph_scratch: &mut Vec<GlyphQuad>,
) {
    let mut cur_scissor: Option<[u32; 4]> = None;
    let mut cur_image: Option<usize> = None;
    let mut batch_start = instances.len() as u32;

    for item in items {
        if cur_scissor != Some(item.scissor) || cur_image != item.image_slot {
            if let Some(sc) = cur_scissor {
                flush_batch(batches, sc, cur_image, batch_start, instances.len() as u32);
            }
            batch_start = instances.len() as u32;
            cur_scissor = Some(item.scissor);
            cur_image = item.image_slot;
        }
        let cmd = &commands[item.cmd_idx];
        match cmd {
            DisplayCommand::Text {
                rect,
                text,
                color,
                font_size,
                bold,
            } => {
                glyph_scratch.clear();
                let fam = item
                    .font_fam_idx
                    .checked_sub(1)
                    .and_then(|i| font_families.get(i as usize))
                    .map(Arc::as_ref);
                font_atlas.layout_text_run_cached_with_family(
                    text,
                    [rect.x, rect.y],
                    *font_size,
                    *bold,
                    scale_factor,
                    fam,
                    glyph_scratch,
                );
                let mut rgba = color.to_f32_array();
                rgba[3] *= item.alpha;
                for g in glyph_scratch.iter() {
                    instances.push(make_quad(
                        [g.x, g.y, g.w, g.h],
                        g.uv,
                        rgba,
                        [0.0; 4],
                        [2.0, 0.0, 0.0, 0.0],
                        &item.clip,
                        item.xform,
                    ));
                }
            }
            _ => push_non_text_quad(
                instances,
                cmd,
                &item.clip,
                item.alpha,
                item.xform,
                image_slots,
            ),
        }
    }

    if let Some(sc) = cur_scissor {
        flush_batch(batches, sc, cur_image, batch_start, instances.len() as u32);
    }
}
