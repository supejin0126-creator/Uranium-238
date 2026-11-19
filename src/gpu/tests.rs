use std::collections::HashMap;

use crate::engine::{Color, DisplayCommand, Rect};
use crate::font::FontAtlas;

use super::{BatchBuffer, QuadInstance, ViewportMetrics};

#[test]
fn batch_builder_handles_clips_rects_images_and_text() {
    let mut atlas = FontAtlas::new();
    let mut batcher = BatchBuffer::new();
    let mut slots = HashMap::new();
    slots.insert("twfwb://logo.png".to_string(), 0usize);

    let cmds = vec![
        DisplayCommand::SolidRect {
            rect: Rect::new(0.0, 0.0, 800.0, 600.0),
            color: Color::rgb(15, 23, 42),
            border_radius: 8.0,
        },
        DisplayCommand::Image {
            rect: Rect::new(20.0, 20.0, 48.0, 48.0),
            src: "twfwb://logo.png".to_string(),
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
            text: "tWFWB 테스트".to_string(),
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
    assert_eq!(std::mem::size_of::<QuadInstance>(), 80);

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
