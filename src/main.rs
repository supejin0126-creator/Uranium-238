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

use uranium_238::font::FontAtlas;
use uranium_238::gpu::GpuRenderer;
use uranium_238::shell::{BrowserShell, KeyAction, ShellAction};
use uranium_238::storage::BrowserStorage;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();

    if args.iter().any(|a| a == "--mcp") {
        let exit_code = uranium_238::mcp::run_stdio_server();
        process::exit(exit_code);
    }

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
            .unwrap_or("uranium://welcome");
        let exit_code = cli::run_dump_layout(url);
        process::exit(exit_code);
    }

    let initial_url = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(String::as_str);

    if let Err(err) = run_gui(initial_url) {
        eprintln!("Uranium-238 GUI error: {err}");
        process::exit(1);
    }
}

fn session_sig(shell: &BrowserShell) -> (usize, usize, String) {
    (shell.tabs.len(), shell.active_tab, shell.active().url.clone())
}

fn maybe_save_session(shell: &mut BrowserShell, last_sig: &mut (usize, usize, String)) {
    let sig = session_sig(shell);
    if sig != *last_sig {
        *last_sig = sig;
        shell.save_session_to_storage();
    }
}

fn run_gui(initial_url: Option<&str>) -> Result<(), String> {
    let event_loop = EventLoop::new().map_err(|e| format!("EventLoop init failed: {e}"))?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let proxy = event_loop.create_proxy();

    let window = Arc::new(
        WindowBuilder::new()
            .with_title("Uranium-238")
            .with_inner_size(LogicalSize::new(1280.0, 820.0))
            .build(&event_loop)
            .map_err(|e| format!("Window creation failed: {e}"))?,
    );
    window.set_ime_allowed(true);

    let mut renderer = GpuRenderer::new(Arc::clone(&window))?;
    let mut font_atlas = FontAtlas::new();
    let (lw, lh) = renderer.logical_size();
    let storage = BrowserStorage::open_default();
    let mut shell = BrowserShell::with_storage_deferred(lw, lh, storage);
    shell.set_text_measurer(Some(font_atlas.text_measurer()));
    shell.enable_async_network(Some(Arc::new(move || {
        let _ = proxy.send_event(());
    })));
    shell.start_gui_session(initial_url);
    let mut last_session_sig = session_sig(&shell);
    let mut clipboard = Clipboard::new().ok();

    let mut cursor_logical = (0.0f32, 0.0f32);
    let mut modifiers = ModifiersState::empty();
    let mut last_title = String::new();

    event_loop
        .run(move |event, elwt| match event {
            Event::UserEvent(()) => {
                if shell.poll_network() {
                    maybe_save_session(&mut shell, &mut last_session_sig);
                    window.request_redraw();
                }
            }
            Event::WindowEvent { window_id, event } if window_id == window.id() => match event {
                WindowEvent::CloseRequested => {
                    shell.save_session_to_storage();
                    elwt.exit();
                }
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
                        maybe_save_session(&mut shell, &mut last_session_sig);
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
                    button: MouseButton::Back,
                    ..
                } => {
                    if shell.handle_key_action(KeyAction::Back) == ShellAction::Redraw {
                        maybe_save_session(&mut shell, &mut last_session_sig);
                        window.request_redraw();
                    }
                }
                WindowEvent::MouseInput {
                    state: ElementState::Pressed,
                    button: MouseButton::Forward,
                    ..
                } => {
                    if shell.handle_key_action(KeyAction::Forward) == ShellAction::Redraw {
                        maybe_save_session(&mut shell, &mut last_session_sig);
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
                    let wheel_action = if modifiers.control_key() {
                        if dy > 0.0 {
                            shell.zoom_in()
                        } else if dy < 0.0 {
                            shell.zoom_out()
                        } else {
                            ShellAction::None
                        }
                    } else {
                        shell.scroll_smooth_by(cursor_logical.0, cursor_logical.1, dy)
                    };
                    if wheel_action == ShellAction::Redraw {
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
                            action = shell.handle_key_action(if alt {
                                KeyAction::GoHome
                            } else {
                                KeyAction::Home
                            });
                        }
                        Key::Named(NamedKey::End) => {
                            action = shell.handle_key_action(KeyAction::End);
                        }
                        Key::Named(NamedKey::PageUp) => {
                            action = shell.handle_key_action(if ctrl {
                                KeyAction::PrevTab
                            } else {
                                KeyAction::PageUp
                            });
                        }
                        Key::Named(NamedKey::PageDown) => {
                            action = shell.handle_key_action(if ctrl {
                                KeyAction::TabSwitch
                            } else {
                                KeyAction::PageDown
                            });
                        }
                        Key::Named(NamedKey::F3) => {
                            action = shell.handle_key_action(if shift {
                                KeyAction::FindPrev
                            } else {
                                KeyAction::FindNext
                            });
                        }
                        Key::Named(NamedKey::F5) => {
                            action = shell.handle_key_action(KeyAction::Reload);
                        }
                        Key::Named(NamedKey::F12) => {
                            action = shell.handle_key_action(KeyAction::ToggleDevTools);
                        }
                        Key::Named(NamedKey::Tab) if ctrl => {
                            action = shell.handle_key_action(if shift {
                                KeyAction::PrevTab
                            } else {
                                KeyAction::TabSwitch
                            });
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
                        Key::Character(ch) if alt && ch.eq_ignore_ascii_case("r") => {
                            action = shell.handle_key_action(KeyAction::ToggleReaderMode);
                        }
                        Key::Character(ch) if ctrl => {
                            if ch.eq_ignore_ascii_case("l") {
                                action = shell.handle_key_action(KeyAction::FocusAddress);
                            } else if shift && ch.eq_ignore_ascii_case("b") {
                                action = shell.handle_key_action(KeyAction::ToggleBookmarksBar);
                            } else if shift && ch.eq_ignore_ascii_case("o") {
                                action = shell.handle_key_action(KeyAction::OpenBookmarks);
                            } else if shift && ch.eq_ignore_ascii_case("t") {
                                action = shell.handle_key_action(KeyAction::ReopenClosedTab);
                            } else if shift && ch.eq_ignore_ascii_case("d") {
                                action = shell.handle_key_action(KeyAction::DuplicateTab);
                            } else if ch.eq_ignore_ascii_case("h") {
                                action = shell.handle_key_action(KeyAction::OpenHistory);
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
                                    shell.show_toast("Copied to clipboard");
                                    action = ShellAction::Redraw;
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
                            } else if ch.len() == 1 && matches!(ch.as_bytes()[0], b'1'..=b'9') {
                                action = shell.handle_key_action(KeyAction::JumpToTab(
                                    (ch.as_bytes()[0] - b'1') as usize,
                                ));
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
                        maybe_save_session(&mut shell, &mut last_session_sig);
                        window.request_redraw();
                    } else if action == ShellAction::Quit {
                        shell.save_session_to_storage();
                        elwt.exit();
                    }
                }
                WindowEvent::RedrawRequested => {
                    let _ = shell.poll_network();
                    for (key, decoded) in shell.take_pending_gpu_images() {
                        renderer.upload_image(&key, &decoded);
                    }
                    let _ = shell.apply_pending_web_fonts(&mut font_atlas);
                    let evicted = renderer.drain_evicted_images();
                    if !evicted.is_empty() {
                        shell.mark_gpu_evicted(&evicted);
                    }

                    let desired_title = format!("{} — Uranium-238", shell.active().title);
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
                if shell.poll_frame_ticks() == ShellAction::Redraw {
                    redraw = true;
                }
                if redraw {
                    window.request_redraw();
                }
                match shell.next_frame_wakeup_ms() {
                    Some(0) => {
                        elwt.set_control_flow(ControlFlow::WaitUntil(
                            Instant::now() + Duration::from_millis(1),
                        ));
                    }
                    Some(ms) => {
                        elwt.set_control_flow(ControlFlow::WaitUntil(
                            Instant::now() + Duration::from_millis(ms.max(1)),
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
