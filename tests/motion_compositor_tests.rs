use std::fs;
use std::path::{Path, PathBuf};

use uranium_238::engine::DisplayCommand;
use uranium_238::font::FontAtlas;
use uranium_238::gpu::{BatchBuffer, ViewportMetrics};
use uranium_238::shell::{BrowserShell, ShellAction, CHROME_TOP_HEIGHT};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("uranium_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn path_to_file_url(path: &Path) -> String {
    let norm = path.to_string_lossy().replace('\\', "/");
    if norm.starts_with('/') {
        format!("file://{norm}")
    } else {
        format!("file:///{norm}")
    }
}

fn collect_transforms(shell: &BrowserShell) -> Vec<[f32; 6]> {
    shell
        .build_frame_commands()
        .into_iter()
        .filter_map(|cmd| match cmd {
            DisplayCommand::PushTransform { matrix } => Some(matrix),
            _ => None,
        })
        .collect()
}

fn frame_contains_text(shell: &BrowserShell, needle: &str) -> bool {
    shell.build_frame_commands().into_iter().any(|cmd| match cmd {
        DisplayCommand::Text { text, .. } => text.contains(needle),
        _ => false,
    })
}

fn find_rendered_text_rect(shell: &BrowserShell, needle: &str) -> (f32, f32, f32, f32) {
    shell
        .build_frame_commands()
        .into_iter()
        .find_map(|cmd| match cmd {
            DisplayCommand::Text { rect, text, .. } if text.contains(needle) => {
                Some((rect.x, rect.y, rect.width, rect.height))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("rendered text containing {needle:?} not found"))
}

#[test]
fn motion_lab_keyframes_advance_transforms_pause_resume_and_sticky_header_hit_test() {
    let mut shell = BrowserShell::new("uranium://motion-lab", 1280.0, 800.0);
    assert!(shell.active().doc.has_active_animations());
    assert!(shell.active().doc.has_sticky_elements());
    assert!(shell.next_frame_wakeup_ms().is_some_and(|ms| ms <= 16));

    // Advance 400ms (25% of 1.6s 360deg spin) -> rotation matrix must become ~90deg ([0, -1, 1, 0, ...]).
    let t0 = collect_transforms(&shell);
    assert!(!t0.is_empty(), "uranium://motion-lab must emit PushTransform commands");
    shell.pump_frame_advance(400);
    let t400 = collect_transforms(&shell);
    assert_ne!(t0, t400, "animated @keyframes transforms must change as virtual clock advances");
    assert!(
        t400.iter().any(|m| m[0].abs() < 0.25 && m[1].abs() > 0.75),
        "expected ~90deg rotation matrix at 400ms of 1.6s spin360, got {t400:?}"
    );

    // Pause animations via JS button -> wakeup clears cleanly, matrices freeze.
    let (px, py, pw, ph) = find_rendered_text_rect(&shell, "Pause / Resume Motion");
    shell.handle_click(px + pw * 0.5, py + ph * 0.5);
    assert!(frame_contains_text(&shell, "Motion State: paused"));
    assert!(!shell.active().doc.has_active_animations());
    assert!(shell.next_frame_wakeup_ms().is_none());

    let frozen = collect_transforms(&shell);
    shell.pump_frame_advance(400);
    assert_eq!(frozen, collect_transforms(&shell));

    // Resume motion -> animations run again.
    let (px, py, pw, ph) = find_rendered_text_rect(&shell, "Pause / Resume Motion");
    shell.handle_click(px + pw * 0.5, py + ph * 0.5);
    assert!(frame_contains_text(&shell, "Motion State: running"));
    assert!(shell.active().doc.has_active_animations());

    // Scroll down 450px -> sticky header stays pinned near top of page viewport and handles clicks.
    shell.handle_scroll_at(500.0, 400.0, -450.0);
    assert!(shell.active().scroll_y >= 400.0);
    let (sx, sy, sw, sh) = find_rendered_text_rect(&shell, "Sticky Quick Action");
    assert!(
        (CHROME_TOP_HEIGHT..=CHROME_TOP_HEIGHT + 50.0).contains(&sy),
        "sticky button must stay clamped near top of viewport after scroll, got y={sy}"
    );
    shell.handle_click(sx + sw * 0.5, sy + sh * 0.5);
    assert!(
        frame_contains_text(&shell, "Sticky: clicked 1"),
        "clicking sticky header after scrolling must update DOM cleanly"
    );
}

#[test]
fn position_sticky_clamps_within_containing_block_bounds() {
    let dir = TempDirGuard::new("motion_sticky_clamp");
    let page = dir.0.join("sticky.html");
    fs::write(
        &page,
        r#"<!DOCTYPE html><html><body style="margin:0;">
          <div style="height: 200px;">Intro Banner</div>
          <div style="height: 600px; background-color: #1e293b;">
            <div style="position: sticky; top: 20px; height: 40px;">STICKY_BOX</div>
          </div>
          <div style="height: 1200px;">Footer Tail</div>
        </body></html>"#,
    )
    .expect("write sticky.html");

    let mut shell = BrowserShell::new(&path_to_file_url(&page), 1280.0, 800.0);
    assert!(shell.active().doc.has_sticky_elements());

    // Before scroll: natural flow position below 200px intro.
    let (_, y_initial, _, _) = find_rendered_text_rect(&shell, "STICKY_BOX");
    assert!(
        (y_initial - (CHROME_TOP_HEIGHT + 200.0)).abs() < 20.0,
        "initial sticky y should match normal flow (~{}), got {y_initial}",
        CHROME_TOP_HEIGHT + 200.0
    );

    // Mid scroll (scroll_y = 350): pinned at viewport top + 20px.
    shell.handle_scroll_at(500.0, 400.0, -350.0);
    let (_, y_mid, _, _) = find_rendered_text_rect(&shell, "STICKY_BOX");
    assert!(
        (y_mid - (CHROME_TOP_HEIGHT + 20.0)).abs() < 8.0,
        "mid-scroll sticky y must pin to top:20px (~{}), got {y_mid}",
        CHROME_TOP_HEIGHT + 20.0
    );

    // Far scroll (scroll_y = 900, container bottom = 800): clamped at container bottom - height (760 - 900 = -140 offscreen).
    shell.handle_scroll_at(500.0, 400.0, -550.0);
    assert!(
        !frame_contains_text(&shell, "STICKY_BOX"),
        "sticky element must stop at parent containing block bottom and scroll offscreen"
    );
}

#[test]
fn hover_transition_interpolates_and_drives_gpu_affine_batches_then_idles() {
    let dir = TempDirGuard::new("motion_hover_gpu");
    let page = dir.0.join("hover.html");
    fs::write(
        &page,
        r#"<!DOCTYPE html><html><body style="margin:0; padding:40px;">
          <div id="box" style="width:160px; height:60px; background-color:#334155; transition: transform 0.2s linear;">HOVER_TARGET</div>
          <style>
            #box:hover { transform: translateX(100px) scale(1.5); }
          </style>
        </body></html>"#,
    )
    .expect("write hover.html");

    let mut shell = BrowserShell::new(&path_to_file_url(&page), 1280.0, 800.0);
    assert!(!shell.active().doc.has_active_animations());
    assert!(shell.next_frame_wakeup_ms().is_none());

    // Hover onto target -> starts 200ms linear transition.
    let (bx, by, bw, bh) = find_rendered_text_rect(&shell, "HOVER_TARGET");
    shell.handle_mouse_move(bx + bw * 0.5, by + bh * 0.5);
    assert!(shell.active().doc.has_active_animations());

    // Mid-way (100ms = 50%): scale ~ 1.25, tx around mid range.
    shell.pump_frame_advance(100);
    let mid_xforms = collect_transforms(&shell);
    assert!(!mid_xforms.is_empty());
    let mid_scale_x = mid_xforms.last().unwrap()[0];
    assert!(
        (mid_scale_x - 1.25).abs() < 0.08,
        "expected ~1.25 scale at 100ms/200ms linear transition, got {mid_scale_x}"
    );

    // Flatten shell frame commands into GPU BatchBuffer and verify non-identity xform_mat/xform_trans.
    let cmds = shell.build_frame_commands();
    let mut atlas = FontAtlas::new();
    let mut batcher = BatchBuffer::new();
    batcher.build(
        &cmds,
        &mut atlas,
        ViewportMetrics {
            logical_w: 1280.0,
            logical_h: 800.0,
            phys_w: 1280,
            phys_h: 800,
            scale_factor: 1.0,
        },
    );
    assert!(
        batcher
            .instances
            .iter()
            .any(|q| (q.xform_mat[0] - mid_scale_x).abs() < 0.01 && q.xform_mat[3] > 1.1),
        "GPU BatchBuffer instances must carry Shell transformed affine matrices"
    );

    // Finish remaining 120ms -> transition settles and engine idles at 0 wakeups.
    shell.pump_frame_advance(120);
    let end_xforms = collect_transforms(&shell);
    let end_scale_x = end_xforms.last().unwrap()[0];
    assert!((end_scale_x - 1.5).abs() < 0.02);
    assert!(!shell.active().doc.has_active_animations());
    assert!(shell.next_frame_wakeup_ms().is_none());
}

#[test]
fn smooth_scroll_converges_cleanly_and_static_pages_have_zero_motion_overhead() {
    // 1. Smooth scroll pacing (<15ms idle + 1..=16ms wakeup) & convergence on tall built-in page
    let mut motion = BrowserShell::new("uranium://bench", 1280.0, 800.0);
    assert_eq!(motion.active().scroll_y, 0.0);
    motion.scroll_smooth_by(500.0, 400.0, -320.0);
    let first_step = motion.active().scroll_y;
    assert!(
        first_step > 10.0 && first_step < 320.0,
        "first smooth scroll step must move immediately without jumping full delta, got {first_step}"
    );
    // Immediate (<15ms) poll_frame_ticks must pace at 60fps instead of busy-spinning Redraw.
    assert_eq!(motion.poll_frame_ticks(), ShellAction::None);
    assert!(motion
        .next_frame_wakeup_ms()
        .is_some_and(|ms| (1..=16).contains(&ms)));
    for _ in 0..45 {
        if !motion.tick_smooth_scroll(16) {
            break;
        }
    }
    assert!(
        (motion.active().scroll_y - 320.0).abs() <= 0.5,
        "smooth scroll must converge cleanly to target 320.0, got {}",
        motion.active().scroll_y
    );

    // 2. Zero overhead on uranium://bench-100k (no transforms/animations/sticky, identity GPU quads)
    let bench = BrowserShell::new("uranium://bench-100k", 1280.0, 800.0);
    assert!(!bench.active().doc.has_active_animations());
    assert!(!bench.active().doc.has_sticky_elements());
    assert!(bench.next_frame_wakeup_ms().is_none());
    let cmds = bench.build_frame_commands();
    assert!(!cmds
        .iter()
        .any(|c| matches!(c, DisplayCommand::PushTransform { .. } | DisplayCommand::PopTransform)));

    let mut atlas = FontAtlas::new();
    let mut batcher = BatchBuffer::new();
    batcher.build(
        &cmds,
        &mut atlas,
        ViewportMetrics {
            logical_w: 1280.0,
            logical_h: 800.0,
            phys_w: 1280,
            phys_h: 800,
            scale_factor: 1.0,
        },
    );
    assert!(batcher
        .instances
        .iter()
        .all(|q| q.xform_mat == [1.0, 0.0, 0.0, 1.0] && q.xform_trans == [0.0; 4]));
}
