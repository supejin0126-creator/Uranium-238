use std::collections::HashMap;

use crate::engine::{Color, DisplayCommand, Rect};
use crate::font::FontAtlas;

use super::{BatchBuffer, ViewportMetrics};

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
