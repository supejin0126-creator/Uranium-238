mod cli;

use std::env;
use std::process;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arboard::Clipboard;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, Event, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, WindowBuilder};

use twfwb::font::FontAtlas;
use twfwb::gpu::GpuRenderer;
use twfwb::shell::{BrowserShell, KeyAction, ShellAction};
use twfwb::storage::BrowserStorage;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();

    if args.iter().any(|a| a == "--headless-bench") {
        let exit_code = cli::run_headless_bench(&args);
        process::exit(exit_code);
    }

    if args.iter().any(|a| a == "--bench-100k") {
        let exit_code = cli::run_bench_100k(&args);
        process::exit(exit_code);
    }

    if args.iter().any(|a| a == "--bench-1m") {
        let exit_code = cli::run_bench_1m(&args);
        process::exit(exit_code);
    }

    if let Some(pos) = args.iter().position(|a| a == "--dump-layout") {
        let url = args
            .get(pos + 1)
            .map(String::as_str)
            .unwrap_or("twfwb://welcome");
        let exit_code = cli::run_dump_layout(url);
        process::exit(exit_code);
    }

    let initial_url = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(String::as_str)
        .unwrap_or("twfwb://welcome");

    if let Err(err) = run_gui(initial_url) {
        eprintln!("tWFWB GUI error: {err}");
        process::exit(1);
    }
}

fn run_gui(initial_url: &str) -> Result<(), String> {
    let event_loop = EventLoop::new().map_err(|e| format!("EventLoop init failed: {e}"))?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let proxy = event_loop.create_proxy();

    let window = Arc::new(
        WindowBuilder::new()
            .with_title("tWFWB — the World Fastest Web Browser")
            .with_inner_size(LogicalSize::new(1280.0, 820.0))
            .build(&event_loop)
            .map_err(|e| format!("Window creation failed: {e}"))?,
    );
    window.set_ime_allowed(true);

    let mut renderer = GpuRenderer::new(Arc::clone(&window))?;
    let mut font_atlas = FontAtlas::new();
    let (lw, lh) = renderer.logical_size();
    let mut shell = BrowserShell::with_storage(initial_url, lw, lh, BrowserStorage::open_default());
    shell.set_text_measurer(Some(font_atlas.text_measurer()));
    shell.enable_async_network(Some(Arc::new(move || {
        let _ = proxy.send_event(());
    })));
    let mut clipboard = Clipboard::new().ok();

    let mut cursor_logical = (0.0f32, 0.0f32);
    let mut modifiers = ModifiersState::empty();
    let mut last_title = String::new();

    event_loop
        .run(move |event, elwt| match event {
            Event::UserEvent(()) => {
                if shell.poll_network() {
                    window.request_redraw();
                }
            }
            Event::WindowEvent { window_id, event } if window_id == window.id() => match event {
                WindowEvent::CloseRequested => elwt.exit(),
                WindowEvent::Resized(phys_size) => {
                    renderer.resize(phys_size.width, phys_size.height, window.scale_factor());
                    let (w, h) = renderer.logical_size();
                    shell.handle_resize(w, h);
                    window.request_redraw();
                }
                WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                    let size = window.inner_size();
                    renderer.resize(size.width, size.height, scale_factor);
                    let (w, h) = renderer.logical_size();
                    shell.handle_resize(w, h);
                    window.request_redraw();
                }
                WindowEvent::ModifiersChanged(mods) => {
                    modifiers = mods.state();
                }
                WindowEvent::CursorMoved { position, .. } => {
                    let scale = window.scale_factor().max(1.0) as f32;
                    let lx = position.x as f32 / scale;
                    let ly = position.y as f32 / scale;
                    cursor_logical = (lx, ly);
                    if shell.handle_mouse_move(lx, ly) == ShellAction::Redraw {
                        window.set_cursor_icon(
                            if shell.pointer_cursor || shell.hover_href.is_some() {
                                CursorIcon::Pointer
                            } else {
                                CursorIcon::Default
                            },
                        );
                        window.request_redraw();
                    }
                }
                WindowEvent::MouseInput {
                    state,
                    button: MouseButton::Left,
                    ..
                } => {
                    let action = match state {
                        ElementState::Pressed => {
                            shell.handle_mouse_down(cursor_logical.0, cursor_logical.1)
                        }
                        ElementState::Released => {
                            shell.handle_mouse_up(cursor_logical.0, cursor_logical.1)
                        }
                    };
                    if let Some(txt) = shell.take_pending_clipboard_text() {
                        if let Some(cb) = clipboard.as_mut() {
                            let _ = cb.set_text(txt);
                        }
                    }
                    if action == ShellAction::Redraw {
                        window.set_cursor_icon(
                            if shell.pointer_cursor || shell.hover_href.is_some() {
                                CursorIcon::Pointer
                            } else {
                                CursorIcon::Default
                            },
                        );
                        window.request_redraw();
                    }
                }
                WindowEvent::MouseInput {
                    state: ElementState::Pressed,
                    button: MouseButton::Right,
                    ..
                } => {
                    if shell.handle_right_click(cursor_logical.0, cursor_logical.1)
                        == ShellAction::Redraw
                    {
                        window.request_redraw();
                    }
                }
                WindowEvent::MouseWheel { delta, .. } => {
                    let dy = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y * 48.0,
                        MouseScrollDelta::PixelDelta(pos) => {
                            pos.y as f32 / window.scale_factor().max(1.0) as f32
                        }
                    };
                    if shell.handle_scroll_at(cursor_logical.0, cursor_logical.1, dy)
                        == ShellAction::Redraw
                    {
                        window.request_redraw();
                    }
                }
                WindowEvent::Ime(Ime::Commit(text)) => {
                    if shell.handle_text_input(&text) == ShellAction::Redraw {
                        window.request_redraw();
                    }
                }
                WindowEvent::KeyboardInput { event: key_ev, .. }
                    if key_ev.state == ElementState::Pressed =>
                {
                    let ctrl = modifiers.control_key();
                    let alt = modifiers.alt_key();
                    let shift = modifiers.shift_key();
                    let mut action = ShellAction::None;

                    match &key_ev.logical_key {
                        Key::Named(NamedKey::Enter) => {
                            action = shell.handle_key_action(if shift {
                                KeyAction::ShiftEnter
                            } else {
                                KeyAction::Enter
                            });
                        }
                        Key::Named(NamedKey::Escape) => {
                            action = shell.handle_key_action(KeyAction::Escape);
                        }
                        Key::Named(NamedKey::Backspace) => {
                            action = shell.handle_key_action(KeyAction::Backspace);
                        }
                        Key::Named(NamedKey::Delete) => {
                            action = shell.handle_key_action(KeyAction::Delete);
                        }
                        Key::Named(NamedKey::ArrowLeft) => {
                            action = shell.handle_key_action(if alt {
                                KeyAction::Back
                            } else {
                                KeyAction::Left
                            });
                        }
                        Key::Named(NamedKey::ArrowRight) => {
                            action = shell.handle_key_action(if alt {
                                KeyAction::Forward
                            } else {
                                KeyAction::Right
                            });
                        }
                        Key::Named(NamedKey::ArrowUp) => {
                            action = shell.handle_key_action(KeyAction::Up);
                        }
                        Key::Named(NamedKey::ArrowDown) => {
                            action = shell.handle_key_action(KeyAction::Down);
                        }
                        Key::Named(NamedKey::Home) => {
                            action = shell.handle_key_action(KeyAction::Home);
                        }
                        Key::Named(NamedKey::End) => {
                            action = shell.handle_key_action(KeyAction::End);
                        }
                        Key::Named(NamedKey::PageUp) => {
                            action = shell.handle_key_action(KeyAction::PageUp);
                        }
                        Key::Named(NamedKey::PageDown) => {
                            action = shell.handle_key_action(KeyAction::PageDown);
                        }
                        Key::Named(NamedKey::F5) => {
                            action = shell.handle_key_action(KeyAction::Reload);
                        }
                        Key::Named(NamedKey::F12) => {
                            action = shell.handle_key_action(KeyAction::ToggleDevTools);
                        }
                        Key::Named(NamedKey::Tab) if ctrl => {
                            action = shell.handle_key_action(KeyAction::TabSwitch);
                        }
                        Key::Named(NamedKey::Tab) => {
                            action = shell.handle_key_action(if shift {
                                KeyAction::FocusPrev
                            } else {
                                KeyAction::FocusNext
                            });
                        }
                        Key::Named(NamedKey::Space) if !ctrl && !alt => {
                            action = shell.handle_key_action(KeyAction::ActivateFocused);
                        }
                        Key::Character(ch) if ctrl => {
                            if ch.eq_ignore_ascii_case("l") {
                                action = shell.handle_key_action(KeyAction::FocusAddress);
                            } else if shift && ch.eq_ignore_ascii_case("b") {
                                action = shell.handle_key_action(KeyAction::ToggleBookmarksBar);
                            } else if ch.eq_ignore_ascii_case("u") {
                                action = shell.handle_key_action(KeyAction::ViewSource);
                            } else if ch.eq_ignore_ascii_case("j") {
                                action = shell.handle_key_action(KeyAction::OpenDownloads);
                            } else if ch.eq_ignore_ascii_case("f") {
                                action = shell.handle_key_action(KeyAction::FindInPage);
                            } else if ch.eq_ignore_ascii_case("d") {
                                action = shell.handle_key_action(KeyAction::ToggleBookmark);
                            } else if ch.eq_ignore_ascii_case("c") {
                                if let Some(txt) = shell.copy_text_for_shortcut() {
                                    if let Some(cb) = clipboard.as_mut() {
                                        let _ = cb.set_text(txt);
                                    }
                                }
                            } else if ch.eq_ignore_ascii_case("v") {
                                if let Some(cb) = clipboard.as_mut() {
                                    if let Ok(txt) = cb.get_text() {
                                        action = shell.handle_key_action(KeyAction::Paste(txt));
                                    }
                                }
                            } else if ch.eq_ignore_ascii_case("t") {
                                action = shell.handle_key_action(KeyAction::NewTab);
                            } else if ch.eq_ignore_ascii_case("w") {
                                action = shell.handle_key_action(KeyAction::CloseTab);
                            } else if ch.eq_ignore_ascii_case("r") {
                                action = shell.handle_key_action(KeyAction::Reload);
                            } else if ch.eq_ignore_ascii_case("a") {
                                action = shell.handle_key_action(KeyAction::SelectAll);
                            } else if ch == "+" || ch == "=" {
                                action = shell.handle_key_action(KeyAction::ZoomIn);
                            } else if ch == "-" || ch == "_" {
                                action = shell.handle_key_action(KeyAction::ZoomOut);
                            } else if ch == "0" {
                                action = shell.handle_key_action(KeyAction::ZoomReset);
                            }
                        }
                        _ => {
                            if !ctrl && !alt {
                                if let Some(txt) = key_ev.text.as_deref() {
                                    action = shell.handle_text_input(txt);
                                }
                            }
                        }
                    }

                    if action == ShellAction::Redraw {
                        window.request_redraw();
                    } else if action == ShellAction::Quit {
                        elwt.exit();
                    }
                }
                WindowEvent::RedrawRequested => {
                    let _ = shell.poll_network();
                    let _ = shell.poll_js_timers();
                    for (key, decoded) in shell.take_pending_gpu_images() {
                        renderer.upload_image(&key, &decoded);
                    }
                    let evicted = renderer.drain_evicted_images();
                    if !evicted.is_empty() {
                        shell.mark_gpu_evicted(&evicted);
                    }

                    let desired_title = format!("{} — tWFWB", shell.active().title);
                    if desired_title != last_title {
                        window.set_title(&desired_title);
                        last_title = desired_title;
                    }
                    let cmds = shell.build_frame_commands();
                    match renderer.render(&cmds, &mut font_atlas) {
                        Ok(gpu_us) => {
                            shell.gpu_last_frame_us = gpu_us;
                        }
                        Err(e) => {
                            eprintln!("Render error: {e}");
                        }
                    }
                }
                _ => {}
            },
            Event::AboutToWait => {
                let mut redraw = shell.poll_network();
                if shell.poll_js_timers() == ShellAction::Redraw {
                    redraw = true;
                }
                if redraw {
                    window.request_redraw();
                }
                match shell.next_js_wakeup_ms() {
                    Some(0) => {
                        window.request_redraw();
                        elwt.set_control_flow(ControlFlow::WaitUntil(
                            Instant::now() + Duration::from_millis(1),
                        ));
                    }
                    Some(ms) => {
                        elwt.set_control_flow(ControlFlow::WaitUntil(
                            Instant::now() + Duration::from_millis(ms),
                        ));
                    }
                    None => {
                        elwt.set_control_flow(ControlFlow::Wait);
                    }
                }
            }
            _ => {}
        })
        .map_err(|e| format!("EventLoop error: {e}"))
}
