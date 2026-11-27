use crate::engine::css::motion::{
    AnimationDirection, AnimationFillMode, AnimationPlayState, TimingFunction, TransformOp,
    TransitionProperty,
};
use crate::engine::css::{parse_stylesheet, Length, Position};
use crate::engine::layout::sticky::{
    eval_transform_ops, inverse_transform_point, transform_point,
};
use crate::engine::{Color, DisplayCommand, PageDocument, Rect};

fn assert_stacks_balanced(cmds: &[DisplayCommand]) {
    let (mut clip, mut opacity, mut transform, mut fixed) = (0i32, 0i32, 0i32, 0i32);
    for cmd in cmds {
        match cmd {
            DisplayCommand::PushClip { .. } | DisplayCommand::PushRoundedClip { .. } => clip += 1,
            DisplayCommand::PopClip => {
                clip -= 1;
                assert!(clip >= 0, "PopClip underflow");
            }
            DisplayCommand::PushOpacity { .. } => opacity += 1,
            DisplayCommand::PopOpacity => {
                opacity -= 1;
                assert!(opacity >= 0, "PopOpacity underflow");
            }
            DisplayCommand::PushTransform { .. } => transform += 1,
            DisplayCommand::PopTransform => {
                transform -= 1;
                assert!(transform >= 0, "PopTransform underflow");
            }
            DisplayCommand::PushFixed => fixed += 1,
            DisplayCommand::PopFixed => {
                fixed -= 1;
                assert!(fixed >= 0, "PopFixed underflow");
            }
            _ => {}
        }
    }
    assert_eq!((clip, opacity, transform, fixed), (0, 0, 0, 0));
}

#[test]
fn css_parses_transform_transition_keyframes_and_sticky() {
    let css = r#"
        @keyframes pulse {
            0%, 100% { transform: scale(1); opacity: 1; }
            50% { transform: scale(1.25); opacity: 0.5; }
        }
        .sticky { position: sticky; top: 12px; }
        .card {
            transform: translate(20px, -10px) rotate(90deg) scale(2);
            transform-origin: top left;
            transition: transform 300ms ease-out 50ms, opacity 0.2s linear;
            animation: pulse 1.2s ease-in-out 100ms infinite alternate both;
        }
        .paused { animation-play-state: paused; }
    "#;
    let sheet = parse_stylesheet(css);
    assert_eq!(sheet.keyframes.len(), 1);
    let kf = &sheet.keyframes[0];
    assert_eq!(kf.name, "pulse");
    assert_eq!(kf.stops.len(), 3);
    assert!((kf.stops[0].offset - 0.0).abs() < 1e-4);
    assert!((kf.stops[1].offset - 0.5).abs() < 1e-4);
    assert!((kf.stops[2].offset - 1.0).abs() < 1e-4);

    let html = r#"<style>"#.to_owned() + css + r#"</style><div class="sticky">S</div><div class="card paused">C</div>"#;
    let doc = PageDocument::render_page(&html, "", 800.0, 600.0);
    assert!(doc.has_sticky_elements());
    // `.paused` overrides `animation-play-state: paused`, so no active running frames.
    assert!(!doc.has_active_animations());
    assert_eq!(doc.next_frame_wakeup_ms(), None);

    let sticky_id = doc.dom.find_first_tag(doc.dom.root, "div").unwrap();
    assert_eq!(doc.styles[sticky_id.0].position, Position::Sticky);

    let card_id = doc.dom.node(sticky_id).next_sibling.unwrap();
    let m = doc.styles[card_id.0].motion.as_deref().unwrap();
    assert_eq!(m.transform.len(), 3);
    assert_eq!(m.transform_origin.x, Length::Percent(0.0));
    assert_eq!(m.transform_origin.y, Length::Percent(0.0));
    let trs = m.resolve_transitions();
    assert_eq!(trs.len(), 2);
    assert_eq!(trs[0].property, TransitionProperty::Transform);
    assert!((trs[0].duration_ms - 300.0).abs() < 1e-3);
    assert!((trs[0].delay_ms - 50.0).abs() < 1e-3);
    assert_eq!(trs[1].property, TransitionProperty::Opacity);
    assert_eq!(trs[1].timing, TimingFunction::Linear);

    let anims = m.resolve_animations();
    assert_eq!(anims.len(), 1);
    assert_eq!(anims[0].name, "pulse");
    assert_eq!(anims[0].iteration_count, None);
    assert_eq!(anims[0].direction, AnimationDirection::Alternate);
    assert_eq!(anims[0].fill_mode, AnimationFillMode::Both);
    assert_eq!(anims[0].play_state, AnimationPlayState::Paused);
}

#[test]
fn affine_transform_composition_origin_and_inverse_are_exact() {
    let rect = Rect::new(100.0, 50.0, 80.0, 40.0);
    let ops = vec![
        TransformOp::Translate(Length::Px(30.0), Length::Px(-10.0)),
        TransformOp::Rotate(std::f32::consts::FRAC_PI_2),
        TransformOp::Scale(2.0, 1.5),
    ];
    let origin = crate::engine::css::TransformOrigin::default(); // center = (140, 70)
    let m = eval_transform_ops(&ops, rect, origin, 800.0, 600.0);

    // Center (140, 70) only translates by (30, -10) -> (170, 60).
    let (cx, cy) = transform_point(&m, 140.0, 70.0);
    assert!((cx - 170.0).abs() < 1e-3);
    assert!((cy - 60.0).abs() < 1e-3);

    // Round-trip inverse on an arbitrary point.
    let (tx, ty) = transform_point(&m, 120.0, 55.0);
    let (ix, iy) = inverse_transform_point(&m, tx, ty).expect("invertible");
    assert!((ix - 120.0).abs() < 1e-3);
    assert!((iy - 55.0).abs() < 1e-3);
}

#[test]
fn css_transition_interpolates_retargets_and_finishes_without_relayout() {
    let html = r#"
        <style>
            body { margin: 0; }
            #box {
                width: 100px; height: 100px;
                background-color: #000000;
                opacity: 1;
                transform: translateX(0px);
                transition: transform 200ms linear, opacity 200ms linear, background-color 200ms linear;
            }
            #box.moved {
                background-color: #ffffff;
                opacity: 0.2;
                transform: translateX(100px);
            }
        </style>
        <div id="box">Box</div>
    "#;
    let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);
    assert!(!doc.has_active_animations());
    assert_eq!(doc.next_frame_wakeup_ms(), None);

    // Trigger transition via JS classList (paint-only: should not alter content height).
    doc.eval_js("document.getElementById('box').classList.add('moved');")
        .unwrap();
    assert!(doc.has_active_animations());
    assert!(doc.next_frame_wakeup_ms().is_some_and(|ms| ms <= 16));

    // At t = 100ms (50% linear): tx ~= 50px, opacity ~= 0.6, bg ~= rgb(128,128,128).
    assert!(doc.tick_frame_advance(100));
    assert_stacks_balanced(doc.display_list());
    let mid_tx = doc.display_list().iter().find_map(|c| match c {
        DisplayCommand::PushTransform { matrix } => Some(matrix[4]),
        _ => None,
    });
    assert!(mid_tx.is_some_and(|tx| (tx - 50.0).abs() < 1.5), "mid_tx={mid_tx:?}");
    let mid_op = doc.display_list().iter().find_map(|c| match c {
        DisplayCommand::PushOpacity { opacity } => Some(*opacity),
        _ => None,
    });
    assert!(mid_op.is_some_and(|op| (op - 0.6).abs() < 0.05), "mid_op={mid_op:?}");

    // Mid-flight retarget back to initial state: should start from ~50px, not jump to 100px!
    doc.eval_js("document.getElementById('box').classList.remove('moved');")
        .unwrap();
    assert!(doc.has_active_animations());
    assert!(doc.tick_frame_advance(100)); // halfway back from 50 -> 0 => ~25px
    let back_tx = doc.display_list().iter().find_map(|c| match c {
        DisplayCommand::PushTransform { matrix } => Some(matrix[4]),
        _ => None,
    });
    assert!(
        back_tx.is_some_and(|tx| (tx - 25.0).abs() < 2.0),
        "expected retargeted tx ~25, got {back_tx:?}"
    );

    // Finish remaining 100ms -> idle, no more wakeups.
    doc.tick_frame_advance(120);
    assert!(!doc.has_active_animations());
    assert_eq!(doc.next_frame_wakeup_ms(), None);
}

#[test]
fn keyframes_infinite_alternate_forwards_and_pause_work() {
    let html = r#"
        <style>
            @keyframes slide {
                from { transform: translateX(0px); opacity: 0.2; }
                to { transform: translateX(100px); opacity: 1; }
            }
            @keyframes fadeOnce {
                from { opacity: 0.2; }
                to { opacity: 0.8; }
            }
            #inf {
                width: 60px; height: 40px; background: #3b82f6;
                animation: slide 200ms linear infinite alternate;
            }
            #once {
                width: 60px; height: 40px; background: #10b981;
                animation: fadeOnce 100ms linear 1 forwards;
            }
        </style>
        <div id="inf">A</div>
        <div id="once">B</div>
    "#;
    let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);
    assert!(doc.has_active_animations());
    assert!(doc.next_frame_wakeup_ms().is_some_and(|ms| ms <= 16));

    // At 100ms: #inf at 50% (tx=50), #once reaches 100% (opacity=0.8, forwards held).
    assert!(doc.tick_frame_advance(100));
    assert_stacks_balanced(doc.display_list());
    let tx1 = doc.display_list().iter().find_map(|c| match c {
        DisplayCommand::PushTransform { matrix } => Some(matrix[4]),
        _ => None,
    });
    assert!(tx1.is_some_and(|tx| (tx - 50.0).abs() < 1.5), "tx1={tx1:?}");

    // At 250ms: #inf is 50ms into reversed 2nd iteration -> 75% (tx=75).
    assert!(doc.tick_frame_advance(150));
    let tx2 = doc.display_list().iter().find_map(|c| match c {
        DisplayCommand::PushTransform { matrix } => Some(matrix[4]),
        _ => None,
    });
    assert!(tx2.is_some_and(|tx| (tx - 75.0).abs() < 1.5), "tx2={tx2:?}");

    // Pause #inf via JS -> no active animations left, frozen at tx ~= 75.
    doc.eval_js("document.getElementById('inf').style.animationPlayState = 'paused';")
        .unwrap();
    assert!(!doc.has_active_animations());
    assert_eq!(doc.next_frame_wakeup_ms(), None);
    let tx_paused = doc.display_list().iter().find_map(|c| match c {
        DisplayCommand::PushTransform { matrix } => Some(matrix[4]),
        _ => None,
    });
    assert!(tx_paused.is_some_and(|tx| (tx - 75.0).abs() < 1.5));
}

#[test]
fn sticky_clamps_within_section_and_hit_tests_after_scroll() {
    let html = r#"
        <style>
            body { margin: 0; }
            .spacer { height: 200px; }
            .section { height: 600px; }
            .bar {
                position: sticky; top: 10px; height: 40px;
                background-color: #2563eb;
            }
            .btn { display: block; height: 40px; }
            .tail { height: 500px; }
        </style>
        <div class="spacer"></div>
        <div class="section">
            <div class="bar"><a class="btn" href="https://sticky.test">Sticky Link</a></div>
            <div style="height: 560px;">Body</div>
        </div>
        <div class="tail"></div>
    "#;
    let doc = PageDocument::render_page(html, "", 800.0, 400.0);
    assert!(doc.has_sticky_elements());

    let find_blue_y = |cmds: &[DisplayCommand]| -> Option<f32> {
        cmds.iter().find_map(|c| match c {
            DisplayCommand::SolidRect { rect, color, .. }
                if *color == Color::rgb(0x25, 0x63, 0xeb) =>
            {
                Some(rect.y)
            }
            _ => None,
        })
    };

    // Before threshold (scroll_y = 0): normal flow y = 200.
    let dl0 = doc.display_list_for_viewport(0.0, 800.0, 400.0);
    assert_stacks_balanced(&dl0);
    assert_eq!(find_blue_y(&dl0), Some(200.0));

    // Mid-section (scroll_y = 350): stuck at scroll_y + top = 360.
    let dl_mid = doc.display_list_for_viewport(350.0, 800.0, 400.0);
    assert_stacks_balanced(&dl_mid);
    assert_eq!(find_blue_y(&dl_mid), Some(360.0));

    // Hit-test at viewport y = 25 (inside stuck bar [10..50]) hits the sticky link!
    let hit = doc.hit_test_viewport(40.0, 25.0, 350.0).expect("hit sticky");
    assert_eq!(hit.href.as_deref(), Some("https://sticky.test"));

    // Past section end (scroll_y = 780): section ends at 800, bar height 40 -> clamped at 760.
    let dl_end = doc.display_list_for_viewport(780.0, 800.0, 400.0);
    assert_stacks_balanced(&dl_end);
    assert_eq!(find_blue_y(&dl_end), Some(760.0));
}

#[test]
fn transformed_element_hit_tests_in_transformed_space() {
    let html = r#"
        <style>
            body { margin: 0; }
            a {
                display: block; width: 80px; height: 40px;
                background: #ef4444;
                transform: translate(150px, 60px);
            }
        </style>
        <a href="https://moved.test">Moved</a>
    "#;
    let doc = PageDocument::render_page(html, "", 800.0, 600.0);
    let dl = doc.display_list_for_viewport(0.0, 800.0, 600.0);
    assert_stacks_balanced(&dl);
    assert!(dl.iter().any(|c| matches!(c, DisplayCommand::PushTransform { .. })));

    // Original untransformed area (20, 20) should NOT hit the moved link.
    let miss = doc.hit_test_viewport(20.0, 20.0, 0.0);
    assert!(miss.as_ref().and_then(|h| h.href.as_deref()) != Some("https://moved.test"));

    // Transformed visual area (170, 80) MUST hit the moved link!
    let hit = doc.hit_test_viewport(170.0, 80.0, 0.0).expect("hit moved");
    assert_eq!(hit.href.as_deref(), Some("https://moved.test"));
}

#[test]
fn static_large_page_has_zero_motion_overhead() {
    let mut html = String::from("<style>.r{height:20px;}</style>");
    for i in 0..2000 {
        html.push_str(&format!("<div class=\"r\">Row {i}</div>"));
    }
    let mut doc = PageDocument::render_page(&html, "", 1280.0, 800.0);
    assert!(!doc.has_active_animations());
    assert!(!doc.has_sticky_elements());
    assert_eq!(doc.next_frame_wakeup_ms(), None);
    assert!(!doc.tick_frame_advance(16));
    assert!(doc
        .display_list()
        .iter()
        .all(|c| !matches!(c, DisplayCommand::PushTransform { .. })));
}

#[test]
fn offscreen_subtrees_stay_o1_culled_while_unrelated_spinner_animates() {
    let mut html = String::from(
        "<style>@keyframes spin{from{transform:rotate(0deg)}to{transform:rotate(360deg)}}\
         body{margin:0}.spin{width:30px;height:30px;background:#38bdf8;animation:spin 1s linear infinite}\
         .group{height:200px}.row{height:20px;background:#1e293b}</style><div class=\"spin\"></div>",
    );
    for g in 0..400 {
        html.push_str("<div class=\"group\">");
        for r in 0..10 {
            html.push_str(&format!("<div class=\"row\">G{g}-{r}</div>"));
        }
        html.push_str("</div>");
    }
    let mut doc = PageDocument::render_page(&html, "", 1280.0, 600.0);
    assert!(doc.has_active_animations());
    assert!(doc.tick_frame_advance(250));
    let culled = doc.display_list_for_viewport(0.0, 1280.0, 600.0);
    assert_stacks_balanced(&culled);
    // 400 groups * 10 rows = 4,000 offscreen boxes; viewport should emit only visible top slice.
    assert!(
        culled.len() < 300,
        "expected O(viewport) culled commands even with active spinner, got {}",
        culled.len()
    );
}

#[test]
fn dynamic_js_transform_pulls_offscreen_box_into_viewport_without_relayout() {
    let html = r#"
        <style>
            body { margin: 0; }
            .spacer { height: 1200px; }
            .wrap { height: 60px; }
            #pull { width: 80px; height: 40px; background-color: #22c55e; }
        </style>
        <div class="spacer"></div>
        <div class="wrap"><div id="pull">Pulled</div></div>
    "#;
    let mut doc = PageDocument::render_page(html, "", 800.0, 400.0);
    let has_green = |cmds: &[DisplayCommand]| {
        cmds.iter().any(|c| {
            matches!(
                c,
                DisplayCommand::SolidRect { color, .. } if *color == Color::rgb(0x22, 0xc5, 0x5e)
            )
        })
    };
    assert!(!has_green(&doc.display_list_for_viewport(0.0, 800.0, 400.0)));

    // Dynamically pull `#pull` from y=1200 up by -1150px into viewport [0..400] without relayout.
    doc.eval_js("document.getElementById('pull').style.transform = 'translateY(-1150px)';")
        .unwrap();
    let dl = doc.display_list_for_viewport(0.0, 800.0, 400.0);
    assert_stacks_balanced(&dl);
    assert!(
        has_green(&dl),
        "dynamically transformed offscreen box must not be falsely culled"
    );
    let hit = doc.hit_test_viewport(40.0, 70.0, 0.0).expect("hit pulled box");
    assert_eq!(hit.text, "Pulled");
}

#[test]
fn animation_delay_and_real_clock_pacing_do_not_spin_redraws() {
    let html = r#"
        <style>
            @keyframes fade { from { opacity: 0.2; } to { opacity: 1; } }
            #delayed {
                width: 50px; height: 50px; background: #f59e0b;
                animation: fade 200ms linear 300ms 1 forwards;
            }
        </style>
        <div id="delayed">D</div>
    "#;
    let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);
    assert!(doc.has_active_animations());
    // During initial 300ms delay: advancing 100ms does NOT mutate visuals (returns false),
    // while keeping animation active and wakeup scheduled for remaining ~200ms.
    assert!(!doc.tick_frame_advance(100));
    assert!(doc.has_active_animations());
    assert!(doc.next_frame_wakeup_ms().is_some_and(|ms| ms >= 150));

    // Past 300ms delay (at 350ms): visuals mutate -> returns true.
    assert!(doc.tick_frame_advance(250));
    // Immediate real-clock poll (< 15ms later) must NOT spin a redraw.
    assert!(!doc.tick_frame());
}

#[test]
fn real_clock_pause_and_resume_does_not_jump_elapsed_time() {
    let html = r#"
        <style>
            @keyframes slide {
                from { transform: translateX(0px); }
                to { transform: translateX(1000px); }
            }
            #box {
                width: 40px; height: 40px; background: #38bdf8;
                animation: slide 1000ms linear infinite;
            }
        </style>
        <div id="box">B</div>
    "#;
    let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);
    assert!(doc.tick_frame_advance(100)); // tx = 100px
    doc.eval_js("document.getElementById('box').style.animationPlayState = 'paused';")
        .unwrap();
    assert!(!doc.has_active_animations());

    // Sleep while paused; stale real-clock anchor must have been cleared.
    std::thread::sleep(std::time::Duration::from_millis(35));

    doc.eval_js("document.getElementById('box').style.animationPlayState = 'running';")
        .unwrap();
    assert!(doc.has_active_animations());
    // Immediate tick_frame after resume must NOT jump forward by the 35ms paused interval.
    assert!(!doc.tick_frame());
    let tx = doc.display_list().iter().find_map(|c| match c {
        DisplayCommand::PushTransform { matrix } => Some(matrix[4]),
        _ => None,
    });
    assert!(
        tx.is_some_and(|x| (x - 100.0).abs() < 2.0),
        "expected no jump on resume (tx ~100), got {tx:?}"
    );
}
