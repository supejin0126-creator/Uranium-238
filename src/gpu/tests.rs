use std::collections::HashMap;

use crate::engine::{Color, DisplayCommand, Rect};
use crate::font::FontAtlas;

use super::{BatchBuffer, QuadInstance, ViewportMetrics};

#[test]
fn batch_builder_handles_clips_rects_images_and_text() {
    let mut atlas = FontAtlas::new();
    let mut batcher = BatchBuffer::new();
    let mut slots = HashMap::new();
    slots.insert("uranium://logo.png".to_string(), 0usize);

    let cmds = vec![
        DisplayCommand::SolidRect {
            rect: Rect::new(0.0, 0.0, 800.0, 600.0),
            color: Color::rgb(15, 23, 42),
            border_radius: 8.0,
        },
        DisplayCommand::Image {
            rect: Rect::new(20.0, 20.0, 48.0, 48.0),
            src: "uranium://logo.png".to_string(),
            border_radius: 6.0,
        },
        DisplayCommand::PushClip {
            rect: Rect::new(10.0, 20.0, 300.0, 200.0),
        },
        DisplayCommand::Border {
            rect: Rect::new(10.0, 20.0, 300.0, 200.0),
            width: 1.0,
            color: Color::rgb(56, 189, 248),
        },
        DisplayCommand::Text {
            rect: Rect::new(20.0, 30.0, 200.0, 24.0),
            text: "Uranium-238 테스트".to_string(),
            color: Color::rgb(255, 255, 255),
            font_size: 16.0,
            bold: true,
        },
        DisplayCommand::PopClip,
    ];

    batcher.build_with_images(
        &cmds,
        &mut atlas,
        ViewportMetrics {
            logical_w: 800.0,
            logical_h: 600.0,
            phys_w: 800,
            phys_h: 600,
            scale_factor: 1.0,
        },
        Some(&slots),
    );
    assert_eq!(batcher.batches.len(), 3);
    assert_eq!(batcher.batches[0].image_slot, None);
    assert_eq!(batcher.batches[1].image_slot, Some(0));
    assert_eq!(batcher.batches[2].scissor, [10, 20, 300, 200]);
    assert!(batcher.instances.len() > 6);
}

#[test]
fn batch_builder_emits_shadow_gradient_circle_and_line() {
    assert_eq!(std::mem::size_of::<QuadInstance>(), 144);

    let mut atlas = FontAtlas::new();
    let mut batcher = BatchBuffer::new();
    let cmds = vec![
        DisplayCommand::BoxShadow {
            rect: Rect::new(40.0, 50.0, 200.0, 100.0),
            offset_x: 0.0,
            offset_y: 8.0,
            blur_radius: 16.0,
            spread_radius: 2.0,
            border_radius: 10.0,
            color: Color::rgba(0, 0, 0, 128),
        },
        DisplayCommand::LinearGradient {
            rect: Rect::new(40.0, 50.0, 200.0, 100.0),
            angle_deg: 90.0,
            start_color: Color::rgb(37, 99, 235),
            end_color: Color::rgb(8, 145, 178),
            border_radius: 10.0,
        },
        DisplayCommand::Circle {
            cx: 120.0,
            cy: 220.0,
            rx: 25.0,
            ry: 15.0,
            fill: Color::rgb(16, 185, 129),
            stroke: Color::rgb(255, 255, 255),
            stroke_width: 2.0,
        },
        DisplayCommand::Line {
            x1: 20.0,
            y1: 260.0,
            x2: 240.0,
            y2: 300.0,
            color: Color::rgb(56, 189, 248),
            width: 3.0,
        },
    ];

    batcher.build(
        &cmds,
        &mut atlas,
        ViewportMetrics {
            logical_w: 800.0,
            logical_h: 600.0,
            phys_w: 800,
            phys_h: 600,
            scale_factor: 1.0,
        },
    );

    assert_eq!(batcher.batches.len(), 1);
    assert_eq!(batcher.instances.len(), 4);

    let shadow = &batcher.instances[0];
    assert_eq!(shadow.params[0], 4.0);
    assert!((shadow.params[1] - 12.0).abs() < 0.01);
    assert!((shadow.params[2] - 16.0).abs() < 0.01);
    assert!((shadow.params[3] - 24.0).abs() < 0.01);
    assert!((shadow.rect[2] - (204.0 + 48.0)).abs() < 0.01);

    let grad = &batcher.instances[1];
    assert_eq!(grad.params[0], 5.0);
    assert!((grad.params[2] - std::f32::consts::FRAC_PI_2).abs() < 0.001);
    assert!(grad.color[2] > 0.8 && grad.color2[1] > 0.5);

    let circ = &batcher.instances[2];
    assert_eq!(circ.params[0], 6.0);
    assert_eq!(circ.params[1], 2.0);
    assert_eq!(circ.uv_rect[0], 25.0);
    assert_eq!(circ.uv_rect[1], 15.0);
    assert!(circ.color[1] > 0.7 && circ.color2[0] > 0.9);

    let line = &batcher.instances[3];
    assert_eq!(line.params[0], 7.0);
    assert!((line.params[1] - 1.5).abs() < 0.01);
    assert!((line.uv_rect[2] - line.uv_rect[0] - 220.0).abs() < 0.01);
    assert!((line.uv_rect[3] - line.uv_rect[1] - 40.0).abs() < 0.01);
}

#[test]
fn rounded_clip_and_opacity_group_batches_and_layer_plan() {
    let mut atlas = FontAtlas::new();
    let mut batcher = BatchBuffer::new();
    let viewport = ViewportMetrics {
        logical_w: 800.0,
        logical_h: 600.0,
        phys_w: 800,
        phys_h: 600,
        scale_factor: 1.0,
    };

    let cmds = vec![
        DisplayCommand::PushRoundedClip {
            rect: Rect::new(20.0, 30.0, 200.0, 100.0),
            border_radius: 14.0,
        },
        DisplayCommand::PushOpacity { opacity: 0.5 },
        DisplayCommand::SolidRect {
            rect: Rect::new(20.0, 30.0, 200.0, 100.0),
            color: Color::rgb(255, 255, 255),
            border_radius: 0.0,
        },
        DisplayCommand::PopOpacity,
        DisplayCommand::PopClip,
    ];

    batcher.build(&cmds, &mut atlas, viewport);
    assert_eq!(batcher.instances.len(), 1);
    let q = &batcher.instances[0];
    assert_eq!(q.clip_rect, [20.0, 30.0, 200.0, 100.0]);
    assert_eq!(q.clip_params[0], 14.0);
    assert_eq!(q.clip_params[1], 1.0);
    assert!((q.color[3] - 0.5).abs() < 0.01);

    let mut plan = super::layers::LayerFramePlan::new();
    plan.build(&cmds, &mut atlas, viewport, None);
    assert_eq!(plan.needed_layers, 1);
    assert!(plan.passes.len() >= 3);
    assert_eq!(plan.instances.len(), 2);
    // Child quad inside offscreen layer stays full alpha while composite quad applies group alpha.
    assert!((plan.instances[0].color[3] - 1.0).abs() < 0.01);
    assert!((plan.instances[1].color[3] - 0.5).abs() < 0.01);
    assert_eq!(plan.instances[1].params[2], 1.0);
    assert_eq!(plan.instances[1].clip_params[1], 1.0);
    // Tight compositing bounds cover only [20, 30, 200, 100] with proportional UV rect.
    assert_eq!(plan.instances[1].rect, [20.0, 30.0, 200.0, 100.0]);
    assert_eq!(
        plan.instances[1].uv_rect,
        [20.0 / 800.0, 30.0 / 600.0, 220.0 / 800.0, 130.0 / 600.0]
    );
}

#[test]
fn empty_and_culled_opacity_groups_emit_zero_offscreen_passes() {
    use super::layers::LayerFramePlan;

    let mut atlas = FontAtlas::new();
    let viewport = ViewportMetrics {
        logical_w: 800.0,
        logical_h: 600.0,
        phys_w: 800,
        phys_h: 600,
        scale_factor: 1.0,
    };

    // An empty PushOpacity..PopOpacity or empty-scissor culled subtree emits 1 pass and 0 layers.
    let cmds = vec![
        DisplayCommand::PushOpacity { opacity: 0.7 },
        DisplayCommand::PopOpacity,
        DisplayCommand::PushOpacity { opacity: 0.4 },
        DisplayCommand::PushClip {
            rect: Rect::new(0.0, 0.0, 0.0, 0.0),
        },
        DisplayCommand::SolidRect {
            rect: Rect::new(10.0, 10.0, 50.0, 20.0),
            color: Color::rgb(255, 255, 255),
            border_radius: 0.0,
        },
        DisplayCommand::PopClip,
        DisplayCommand::PopOpacity,
    ];

    let mut plan = LayerFramePlan::new();
    plan.build(&cmds, &mut atlas, viewport, None);
    assert_eq!(plan.needed_layers, 0);
    assert_eq!(plan.passes.len(), 1);
    assert!(plan.instances.is_empty());
}

#[test]
fn deep_opacity_nesting_beyond_pool_propagates_bounds_to_pooled_parent() {
    use super::layers::{LayerFramePlan, MAX_OPACITY_LAYERS};

    let mut atlas = FontAtlas::new();
    let viewport = ViewportMetrics {
        logical_w: 800.0,
        logical_h: 600.0,
        phys_w: 800,
        phys_h: 600,
        scale_factor: 1.0,
    };

    // Nest 10 opacity groups (depths 9..=10 exceed MAX_OPACITY_LAYERS=8 and share Offscreen(7)).
    let mut cmds = Vec::new();
    for _ in 0..(MAX_OPACITY_LAYERS + 2) {
        cmds.push(DisplayCommand::PushOpacity { opacity: 0.9 });
    }
    cmds.push(DisplayCommand::SolidRect {
        rect: Rect::new(30.0, 40.0, 120.0, 50.0),
        color: Color::rgb(255, 255, 255),
        border_radius: 0.0,
    });
    for _ in 0..(MAX_OPACITY_LAYERS + 2) {
        cmds.push(DisplayCommand::PopOpacity);
    }

    let mut plan = LayerFramePlan::new();
    plan.build(&cmds, &mut atlas, viewport, None);
    assert_eq!(plan.needed_layers, MAX_OPACITY_LAYERS);
    // Child quad + 8 pooled composite quads must all retain the [30, 40, 120, 50] bounds.
    assert_eq!(plan.instances.len(), 1 + MAX_OPACITY_LAYERS);
    for inst in &plan.instances {
        assert_eq!(inst.rect, [30.0, 40.0, 120.0, 50.0]);
    }
    // Depth 9 & 10 (unpooled: 0.9 * 0.9 = 0.81) scaled the child quad alpha before compositing.
    assert!((plan.instances[0].color[3] - 0.81).abs() < 0.01);
}

#[test]
fn nested_and_sibling_opacity_groups_preserve_outer_draws_without_reclearing() {
    use super::layers::{LayerFramePlan, LayerTarget};

    let mut atlas = FontAtlas::new();
    let viewport = ViewportMetrics {
        logical_w: 800.0,
        logical_h: 600.0,
        phys_w: 800,
        phys_h: 600,
        scale_factor: 1.0,
    };

    let rect_cmd = |y: f32, r: u8| DisplayCommand::SolidRect {
        rect: Rect::new(10.0, y, 100.0, 20.0),
        color: Color::rgb(r, 100, 150),
        border_radius: 0.0,
    };

    // Outer layer Offscreen(0) renders Header, then two nested inner Offscreen(1) groups, then Footer.
    let cmds = vec![
        DisplayCommand::PushOpacity { opacity: 0.8 },
        rect_cmd(10.0, 200),
        DisplayCommand::PushOpacity { opacity: 0.5 },
        rect_cmd(40.0, 120),
        DisplayCommand::PopOpacity,
        DisplayCommand::PushOpacity { opacity: 0.6 },
        rect_cmd(70.0, 160),
        DisplayCommand::PopOpacity,
        rect_cmd(100.0, 240),
        DisplayCommand::PopOpacity,
    ];

    let mut plan = LayerFramePlan::new();
    plan.build(&cmds, &mut atlas, viewport, None);
    assert_eq!(plan.needed_layers, 2);

    let off0_clears: Vec<bool> = plan
        .passes
        .iter()
        .filter(|p| p.target == LayerTarget::Offscreen(0))
        .map(|p| p.clear_existing)
        .collect();
    assert_eq!(
        off0_clears,
        vec![true, false, false],
        "only the first pass targeting Offscreen(0) may clear; subsequent passes must preserve Header & Inner1"
    );

    let off1_clears: Vec<bool> = plan
        .passes
        .iter()
        .filter(|p| p.target == LayerTarget::Offscreen(1))
        .map(|p| p.clear_existing)
        .collect();
    assert_eq!(
        off1_clears,
        vec![true, true],
        "each fresh sibling entering Offscreen(1) must clear before drawing"
    );
}

#[test]
fn parallel_batch_builder_matches_sequential_and_culls_offscreen_primitives() {
    let mut atlas = FontAtlas::new();
    let viewport = ViewportMetrics {
        logical_w: 1280.0,
        logical_h: 800.0,
        phys_w: 1280,
        phys_h: 800,
        scale_factor: 1.0,
    };

    // Build > 2,500 commands mixing visible and offscreen rects, clips, opacity, and text.
    let mut cmds = Vec::with_capacity(2800);
    for i in 0..700 {
        let y = (i % 40) as f32 * 18.0;
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(10.0, y, 200.0, 16.0),
            color: Color::rgb(30, 41, 59),
            border_radius: 4.0,
        });
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(16.0, y + 2.0, 180.0, 14.0),
            text: format!("Row #{i} 한글"),
            color: Color::rgb(226, 232, 240),
            font_size: 13.0,
            bold: i % 2 == 0,
        });
        // Completely offscreen rect and border below viewport (must be culled).
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(10.0, 5000.0 + y, 200.0, 16.0),
            color: Color::rgb(255, 0, 0),
            border_radius: 0.0,
        });
        cmds.push(DisplayCommand::Border {
            rect: Rect::new(10.0, 5000.0 + y, 200.0, 16.0),
            width: 1.0,
            color: Color::rgb(0, 255, 0),
        });
    }

    let mut parallel_buf = BatchBuffer::new();
    parallel_buf.build(&cmds, &mut atlas, viewport);

    let mut seq_buf = BatchBuffer::new();
    seq_buf.build_sequential(&cmds, &mut atlas, viewport, None);

    assert_eq!(parallel_buf.batches, seq_buf.batches);
    assert_eq!(parallel_buf.instances.len(), seq_buf.instances.len());
    for (p, s) in parallel_buf.instances.iter().zip(seq_buf.instances.iter()) {
        assert_eq!(p.rect, s.rect);
        assert_eq!(p.uv_rect, s.uv_rect);
        assert_eq!(p.color, s.color);
        assert_eq!(p.params, s.params);
    }
    // Verify offscreen red rects were culled completely.
    assert!(parallel_buf.instances.iter().all(|q| q.rect[1] < 1000.0));
}

#[test]
fn push_transform_batches_match_parallel_expand_clip_and_compose_layers() {
    use super::layers::LayerFramePlan;
    use super::transform::{transform_rect_aabb, IDENTITY_XFORM};

    let mut atlas = FontAtlas::new();
    let viewport = ViewportMetrics {
        logical_w: 800.0,
        logical_h: 600.0,
        phys_w: 800,
        phys_h: 600,
        scale_factor: 1.0,
    };

    // 1. Sequential == Parallel equivalence under >2,500 commands with PushTransform/PopTransform
    let mut cmds = Vec::with_capacity(2800);
    // Rotation around (100, 100) by 90deg maps offscreen (100, -300) into onscreen range (500, 100).
    let rot90 = [0.0f32, -1.0, 1.0, 0.0, 200.0, 0.0];
    let translate_offscreen = [1.0f32, 0.0, 0.0, 1.0, 3000.0, 0.0];
    cmds.push(DisplayCommand::PushTransform { matrix: rot90 });
    cmds.push(DisplayCommand::SolidRect {
        rect: Rect::new(100.0, -300.0, 80.0, 40.0),
        color: Color::rgb(56, 189, 248),
        border_radius: 4.0,
    });
    cmds.push(DisplayCommand::PopTransform);
    cmds.push(DisplayCommand::PushTransform {
        matrix: translate_offscreen,
    });
    cmds.push(DisplayCommand::SolidRect {
        rect: Rect::new(20.0, 20.0, 80.0, 40.0),
        color: Color::rgb(239, 68, 68),
        border_radius: 0.0,
    });
    cmds.push(DisplayCommand::PopTransform);

    for i in 0..700 {
        cmds.push(DisplayCommand::PushTransform {
            matrix: [1.0, 0.0, 0.0, 1.0, (i % 5) as f32, 0.0],
        });
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(10.0, (i % 20) as f32 * 20.0, 100.0, 14.0),
            color: Color::rgb(30, 41, 59),
            border_radius: 2.0,
        });
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(14.0, (i % 20) as f32 * 20.0 + 2.0, 90.0, 12.0),
            text: format!("Xform #{i}"),
            color: Color::rgb(226, 232, 240),
            font_size: 12.0,
            bold: false,
        });
        cmds.push(DisplayCommand::PopTransform);
    }

    let mut parallel_buf = BatchBuffer::new();
    parallel_buf.build(&cmds, &mut atlas, viewport);
    let mut seq_buf = BatchBuffer::new();
    seq_buf.build_sequential(&cmds, &mut atlas, viewport, None);

    assert_eq!(parallel_buf.batches, seq_buf.batches);
    assert_eq!(parallel_buf.instances.len(), seq_buf.instances.len());
    for (p, s) in parallel_buf.instances.iter().zip(seq_buf.instances.iter()) {
        assert_eq!(p.rect, s.rect);
        assert_eq!(p.xform_mat, s.xform_mat);
        assert_eq!(p.xform_trans, s.xform_trans);
    }
    // Rotated element stayed visible; offscreen-translated red element was culled.
    assert_eq!(seq_buf.instances[0].xform_mat, [0.0, -1.0, 1.0, 0.0]);
    assert_eq!(seq_buf.instances[0].xform_trans, [200.0, 0.0, 0.0, 0.0]);
    assert!(seq_buf
        .instances
        .iter()
        .all(|q| (q.xform_trans[0] - 3000.0).abs() > 1.0));

    // 2. PushOpacity wrapping PushTransform expands offscreen composite bounds and avoids double-xform.
    let c = std::f32::consts::FRAC_1_SQRT_2;
    let rot45 = [c, -c, c, c, 200.0, 200.0];
    let layered = vec![
        DisplayCommand::PushOpacity { opacity: 0.7 },
        DisplayCommand::PushTransform { matrix: rot45 },
        DisplayCommand::SolidRect {
            rect: Rect::new(0.0, 0.0, 100.0, 40.0),
            color: Color::rgb(16, 185, 129),
            border_radius: 6.0,
        },
        DisplayCommand::PopTransform,
        DisplayCommand::PopOpacity,
    ];
    let mut plan = LayerFramePlan::new();
    plan.build(&layered, &mut atlas, viewport, None);
    assert_eq!(plan.instances.len(), 2);
    assert_eq!(plan.instances[0].xform_mat, [c, -c, c, c]);
    let expected = transform_rect_aabb(rot45, Rect::new(0.0, 0.0, 100.0, 40.0));
    assert!((plan.instances[1].rect[0] - expected.x).abs() < 0.01);
    assert!((plan.instances[1].rect[2] - expected.width).abs() < 0.01);
    assert_eq!(
        plan.instances[1].xform_mat,
        [IDENTITY_XFORM[0], IDENTITY_XFORM[1], IDENTITY_XFORM[2], IDENTITY_XFORM[3]]
    );
}
