#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod ddc;
mod sync;
mod tray;
mod ui;

use crate::config::Config;
use crate::sync::SyncEngine;
use crate::tray::{TrayManager, TrayMsg, TrayStatus};
use crate::ui::SettingsWindow;
use anyhow::Result;
use glow::HasContext;
use parking_lot::RwLock;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::WindowBuilder;
use tao::dpi::LogicalSize;

// For OpenGL context
use glutin::config::ConfigTemplateBuilder;
use glutin::context::{ContextApi, ContextAttributesBuilder, PossiblyCurrentContext};
use glutin::prelude::*;
use glutin::surface::{Surface, SurfaceAttributesBuilder, WindowSurface};
use raw_window_handle::HasWindowHandle;

fn main() -> Result<()> {
    // Initialize logging
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format_timestamp_secs()
        .init();

    log::info!("Starting Brightness Sync with tao event loop");

    // Load configuration
    let config = Config::load().unwrap_or_else(|e| {
        log::warn!("Failed to load config, using defaults: {}", e);
        Config::default()
    });
    let config = Arc::new(RwLock::new(config));

    // Create sync engine
    let mut sync_engine = SyncEngine::new(Arc::clone(&config));
    if let Err(e) = sync_engine.start() {
        log::error!("Failed to start sync engine: {}", e);
    }

    // Create event loop
    let event_loop = EventLoop::new();

    // Create window (initially hidden)
    let window = WindowBuilder::new()
        .with_title("Brightness Sync Settings")
        .with_inner_size(LogicalSize::new(420.0, 520.0))
        .with_min_inner_size(LogicalSize::new(350.0, 400.0))
        .with_visible(false)
        .build(&event_loop)?;

    // Set up OpenGL context
    let (gl_context, gl_surface, gl_display) = create_gl_context(&window)?;
    let gl = unsafe {
        glow::Context::from_loader_function(|s| {
            gl_display.get_proc_address(&std::ffi::CString::new(s).unwrap()) as *const _
        })
    };
    let gl = Arc::new(gl);

    // Create egui context and painter
    let egui_ctx = egui::Context::default();
    egui_ctx.set_visuals(egui::Visuals::dark());

    let mut painter = egui_glow::Painter::new(gl.clone(), "", None, false)
        .map_err(|e| anyhow::anyhow!("Failed to create painter: {}", e))?;

    // Create settings window state
    let mut settings_ui = SettingsWindow::new(Arc::clone(&config));

    // Initialize tray
    let tray = match TrayManager::new() {
        Ok(t) => {
            // Initial tray status update
            let cfg = config.read();
            let status = match sync_engine.last_brightness() {
                Some(b) if sync_engine.is_paused() => TrayStatus::Paused(b),
                Some(b) => TrayStatus::Active(b),
                None => TrayStatus::Error,
            };
            t.update_status(status, cfg.tray_text_color);
            drop(cfg);
            Some(t)
        }
        Err(e) => {
            log::error!("Failed to create tray: {}", e);
            None
        }
    };

    let mut window_visible = false;
    let mut raw_input = egui::RawInput::default();
    let mut cursor_pos = egui::Pos2::ZERO; // Track cursor position for click events
    let mut last_tray_brightness: Option<u8> = None; // Track last displayed brightness
    let mut last_tray_paused = sync_engine.is_paused(); // Track last paused state
    let mut last_tray_text_color = config.read().tray_text_color; // Track last text color

    // Run event loop
    event_loop.run(move |event, _, control_flow| {
        // Poll for tray events
        if let Some(ref tray) = tray {
            while let Some(msg) = tray.try_recv() {
                log::info!("Tray message: {:?}", msg);
                match msg {
                    TrayMsg::OpenSettings => {
                        window.set_visible(true);
                        window.set_focus();
                        window_visible = true;
                    }
                    TrayMsg::DoubleClick => {
                        // Double-click on tray icon opens settings
                        window.set_visible(true);
                        window.set_focus();
                        window_visible = true;
                    }
                    TrayMsg::TogglePause => {
                        if sync_engine.is_paused() {
                            sync_engine.resume();
                            log::info!("Sync resumed");
                        } else {
                            sync_engine.pause();
                            log::info!("Sync paused");
                        }
                        // Tray status will be updated in MainEventsCleared
                    }
                    TrayMsg::Exit => {
                        log::info!("Exit requested");
                        *control_flow = ControlFlow::Exit;
                        return;
                    }
                }
            }
        }

        match event {
            Event::WindowEvent { event, .. } => {
                // Convert tao events to egui events (scale for HiDPI)
                let scale = window.scale_factor() as f32;
                if let Some(egui_event) = convert_window_event(&event, &mut cursor_pos, scale) {
                    raw_input.events.push(egui_event);
                    window.request_redraw();
                }

                match event {
                    WindowEvent::CloseRequested => {
                        // Hide window instead of closing
                        window.set_visible(false);
                        window_visible = false;
                    }
                    WindowEvent::Resized(size) => {
                        if size.width > 0 && size.height > 0 {
                            gl_surface.resize(
                                &gl_context,
                                NonZeroU32::new(size.width).unwrap(),
                                NonZeroU32::new(size.height).unwrap(),
                            );
                            raw_input.screen_rect = Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(size.width as f32, size.height as f32),
                            ));
                        }
                    }
                    _ => {}
                }
            }
            Event::RedrawRequested(_) if window_visible => {
                let size = window.inner_size();
                let scale_factor = window.scale_factor() as f32;

                // Set pixels per point for HiDPI scaling
                egui_ctx.set_pixels_per_point(scale_factor);

                // Set up screen rect (in logical pixels)
                raw_input.screen_rect = Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(size.width as f32 / scale_factor, size.height as f32 / scale_factor),
                ));

                // Run egui
                let full_output = egui_ctx.run(raw_input.take(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        if settings_ui.show_content_with_close(ui) {
                            window.set_visible(false);
                            window_visible = false;
                        }
                    });
                });

                // Paint
                unsafe {
                    gl.viewport(0, 0, size.width as i32, size.height as i32);
                    gl.clear_color(0.1, 0.1, 0.1, 1.0);
                    gl.clear(glow::COLOR_BUFFER_BIT);
                }

                let clipped_primitives = egui_ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
                painter.paint_and_update_textures(
                    [size.width, size.height],
                    full_output.pixels_per_point,
                    &clipped_primitives,
                    &full_output.textures_delta,
                );

                gl_surface.swap_buffers(&gl_context).unwrap();

                // Request another frame if egui needs it (animations, interactions)
                if egui_ctx.has_requested_repaint() {
                    window.request_redraw();
                }
            }
            Event::MainEventsCleared => {
                // Update tray icon if brightness, paused state, or text color changed
                if let Some(ref tray) = tray {
                    let current_brightness = sync_engine.last_brightness();
                    let current_paused = sync_engine.is_paused();
                    let current_text_color = config.read().tray_text_color;

                    let needs_update = current_brightness != last_tray_brightness
                        || current_paused != last_tray_paused
                        || current_text_color != last_tray_text_color;

                    if needs_update {
                        let status = match current_brightness {
                            Some(b) if current_paused => TrayStatus::Paused(b),
                            Some(b) => TrayStatus::Active(b),
                            None => TrayStatus::Error,
                        };
                        tray.update_status(status, current_text_color);
                        last_tray_brightness = current_brightness;
                        last_tray_paused = current_paused;
                        last_tray_text_color = current_text_color;
                    }
                }

                // Note: Redraws are requested by egui when needed (via repaint_after)
                // No need to continuously request redraws here
            }
            Event::LoopDestroyed => {
                painter.destroy();
                log::info!("Application exiting");
            }
            _ => {}
        }

        // Keep polling for tray events even when idle
        *control_flow = ControlFlow::WaitUntil(
            std::time::Instant::now() + Duration::from_millis(100)
        );
    });
}

fn create_gl_context(
    window: &tao::window::Window,
) -> Result<(PossiblyCurrentContext, Surface<WindowSurface>, glutin::display::Display)> {
    use glutin::display::DisplayApiPreference;
    use raw_window_handle::HasDisplayHandle;

    let display_handle = window.display_handle()?.as_raw();
    let window_handle = window.window_handle()?.as_raw();

    // Create display
    let display = unsafe {
        glutin::display::Display::new(display_handle, DisplayApiPreference::Wgl(Some(window_handle)))?
    };

    // Create config
    let config_template = ConfigTemplateBuilder::new().build();
    let config = unsafe {
        display
            .find_configs(config_template)?
            .next()
            .ok_or_else(|| anyhow::anyhow!("No GL config found"))?
    };

    // Create context
    let context_attrs = ContextAttributesBuilder::new()
        .with_context_api(ContextApi::OpenGl(None))
        .build(Some(window_handle));

    let context = unsafe {
        display
            .create_context(&config, &context_attrs)?
    };

    // Create surface
    let size = window.inner_size();
    let surface_attrs = SurfaceAttributesBuilder::<WindowSurface>::new().build(
        window_handle,
        NonZeroU32::new(size.width.max(1)).unwrap(),
        NonZeroU32::new(size.height.max(1)).unwrap(),
    );
    let surface = unsafe {
        display.create_window_surface(&config, &surface_attrs)?
    };

    // Make context current
    let context = context.make_current(&surface)?;

    Ok((context, surface, display))
}

/// Convert tao window events to egui events
fn convert_window_event(event: &WindowEvent, cursor_pos: &mut egui::Pos2, scale: f32) -> Option<egui::Event> {
    use tao::event::{ElementState, MouseButton as TaoMouseButton};

    match event {
        WindowEvent::CursorMoved { position, .. } => {
            // Convert physical pixels to logical pixels and track position
            *cursor_pos = egui::pos2(
                position.x as f32 / scale,
                position.y as f32 / scale,
            );
            Some(egui::Event::PointerMoved(*cursor_pos))
        }
        WindowEvent::CursorLeft { .. } => {
            // Cursor left window - tell egui pointer is gone
            Some(egui::Event::PointerGone)
        }
        WindowEvent::MouseInput { state, button, .. } => {
            // Use tracked cursor position (reliable) instead of querying window
            let button = match button {
                TaoMouseButton::Left => egui::PointerButton::Primary,
                TaoMouseButton::Right => egui::PointerButton::Secondary,
                TaoMouseButton::Middle => egui::PointerButton::Middle,
                _ => return None,
            };
            let pressed = *state == ElementState::Pressed;
            Some(egui::Event::PointerButton {
                pos: *cursor_pos,
                button,
                pressed,
                modifiers: egui::Modifiers::default(),
            })
        }
        WindowEvent::MouseWheel { delta, .. } => {
            let delta = match delta {
                tao::event::MouseScrollDelta::LineDelta(x, y) => egui::vec2(*x * 24.0, *y * 24.0),
                tao::event::MouseScrollDelta::PixelDelta(pos) => egui::vec2(pos.x as f32, pos.y as f32),
                _ => return None,
            };
            Some(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta,
                modifiers: egui::Modifiers::default(),
            })
        }
        WindowEvent::KeyboardInput { event, .. } => {
            // Basic key handling - handle text input and key presses
            if event.state == ElementState::Pressed {
                if let Some(text) = &event.text {
                    let s = text.to_string();
                    if !s.is_empty() && !s.chars().next().unwrap().is_control() {
                        return Some(egui::Event::Text(s));
                    }
                }
            }

            if let Some(key) = convert_key_code(event.key_without_modifiers()) {
                let pressed = event.state == ElementState::Pressed;
                Some(egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: event.repeat,
                    modifiers: egui::Modifiers::default(),
                })
            } else {
                None
            }
        }
        _ => None,
    }
}

fn convert_key_code(key: tao::keyboard::Key<'_>) -> Option<egui::Key> {
    use tao::keyboard::Key;

    match key {
        Key::ArrowDown => Some(egui::Key::ArrowDown),
        Key::ArrowLeft => Some(egui::Key::ArrowLeft),
        Key::ArrowRight => Some(egui::Key::ArrowRight),
        Key::ArrowUp => Some(egui::Key::ArrowUp),
        Key::Escape => Some(egui::Key::Escape),
        Key::Tab => Some(egui::Key::Tab),
        Key::Backspace => Some(egui::Key::Backspace),
        Key::Enter => Some(egui::Key::Enter),
        Key::Space => Some(egui::Key::Space),
        Key::Home => Some(egui::Key::Home),
        Key::End => Some(egui::Key::End),
        Key::PageUp => Some(egui::Key::PageUp),
        Key::PageDown => Some(egui::Key::PageDown),
        Key::Delete => Some(egui::Key::Delete),
        _ => None,
    }
}
