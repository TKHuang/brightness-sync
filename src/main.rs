#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod ddc;
#[cfg(windows)]
mod instance;
mod sync;
mod tray;
mod ui;

use crate::config::Config;
use crate::sync::SyncEngine;
use crate::tray::{TrayManager, TrayMsg, TrayStatus};
use anyhow::Result;
use parking_lot::RwLock;
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use tao::event::Event;
use tao::event_loop::{ControlFlow, EventLoop};

const SETTINGS_ARG: &str = "--settings";
const CONFIG_POLL_INTERVAL: Duration = Duration::from_millis(500);

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format_timestamp_secs()
        .init();

    let settings = std::env::args_os().skip(1).any(|arg| arg == SETTINGS_ARG);
    #[cfg(windows)]
    let Some(_instance) = instance::claim(if settings { "settings" } else { "tray" })?
    else {
        log::info!("Brightness Sync is already running");
        return Ok(());
    };

    if settings {
        log::info!("Starting settings UI");
        return ui::run();
    }

    log::info!("Starting Brightness Sync with tao event loop");

    let config = Config::load().unwrap_or_else(|e| {
        log::warn!("Failed to load config, using defaults: {}", e);
        Config::default()
    });
    let config = Arc::new(RwLock::new(config));

    let mut sync_engine = SyncEngine::new(Arc::clone(&config));
    if let Err(e) = sync_engine.start() {
        log::error!("Failed to start sync engine: {}", e);
    }

    let event_loop = EventLoop::new();

    let tray = match TrayManager::new() {
        Ok(t) => {
            let cfg = config.read();
            let status = match sync_engine.last_brightness() {
                b if sync_engine.is_paused() => TrayStatus::Paused(b),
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

    let mut settings_child: Option<Child> = None;
    let mut config_mtime = config_modified_time();
    let mut last_config_check = Instant::now();
    let mut last_tray_brightness: Option<u8> = None;
    let mut last_tray_paused = sync_engine.is_paused();
    let mut last_tray_text_color = config.read().tray_text_color;

    event_loop.run(move |event, _, control_flow| {
        if let Some(ref tray) = tray {
            while let Some(msg) = tray.try_recv() {
                log::info!("Tray message: {:?}", msg);
                match msg {
                    TrayMsg::OpenSettings | TrayMsg::DoubleClick => {
                        open_settings(&mut settings_child);
                    }
                    TrayMsg::TogglePause => {
                        if sync_engine.is_paused() {
                            sync_engine.resume();
                            log::info!("Sync resumed");
                        } else {
                            sync_engine.pause();
                            log::info!("Sync paused");
                        }
                    }
                    TrayMsg::Exit => {
                        log::info!("Exit requested");
                        stop_settings(&mut settings_child);
                        *control_flow = ControlFlow::Exit;
                        return;
                    }
                }
            }
        }

        match event {
            Event::MainEventsCleared => {
                if let Some(child) = settings_child.as_mut() {
                    match child.try_wait() {
                        Ok(None) => {
                            if last_config_check.elapsed() >= CONFIG_POLL_INTERVAL {
                                last_config_check = Instant::now();
                                let modified = config_modified_time();
                                if modified != config_mtime {
                                    config_mtime = modified;
                                    reload_config(&config, &sync_engine);
                                }
                            }
                        }
                        Ok(Some(status)) => {
                            log::info!("Settings UI exited: {}", status);
                            settings_child = None;
                            config_mtime = config_modified_time();
                            reload_config(&config, &sync_engine);
                        }
                        Err(e) => {
                            log::warn!("Failed to query settings UI process: {}", e);
                            settings_child = None;
                            config_mtime = config_modified_time();
                            reload_config(&config, &sync_engine);
                        }
                    }
                }

                if let Some(ref tray) = tray {
                    let current_brightness = sync_engine.last_brightness();
                    let current_paused = sync_engine.is_paused();
                    let current_text_color = config.read().tray_text_color;

                    let needs_update = current_brightness != last_tray_brightness
                        || current_paused != last_tray_paused
                        || current_text_color != last_tray_text_color;

                    if needs_update {
                        let status = match current_brightness {
                            b if current_paused => TrayStatus::Paused(b),
                            Some(b) => TrayStatus::Active(b),
                            None => TrayStatus::Error,
                        };
                        tray.update_status(status, current_text_color);
                        last_tray_brightness = current_brightness;
                        last_tray_paused = current_paused;
                        last_tray_text_color = current_text_color;
                    }
                }
            }
            Event::LoopDestroyed => {
                stop_settings(&mut settings_child);
                log::info!("Application exiting");
            }
            _ => {}
        }

        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(100));
    });
}

fn config_modified_time() -> Option<SystemTime> {
    let path = Config::config_path().ok()?;
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
}

/// Reload the config from disk; on any error the current working config is kept.
fn reload_config(config: &Arc<RwLock<Config>>, sync_engine: &SyncEngine) {
    match Config::load() {
        Ok(new_config) => {
            let mut current = config.write();
            let sync_changed = current.source_monitor != new_config.source_monitor
                || current.targets != new_config.targets;
            *current = new_config;
            log::info!("Config reloaded from disk");
            if sync_changed {
                sync_engine.force_sync();
            }
        }
        Err(e) => {
            log::warn!("Config reload failed, keeping current config: {}", e);
        }
    }
}

/// Spawn the settings child once; refocus it if it is already running.
fn open_settings(child: &mut Option<Child>) {
    if let Some(existing) = child.as_mut() {
        match existing.try_wait() {
            Ok(None) => {
                focus_process_window(existing.id());
                return;
            }
            Ok(Some(_)) | Err(_) => *child = None,
        }
    }

    let spawned = std::env::current_exe()
        .map_err(anyhow::Error::from)
        .and_then(|exe| {
            Command::new(exe)
                .arg(SETTINGS_ARG)
                .spawn()
                .map_err(anyhow::Error::from)
        });
    match spawned {
        Ok(new_child) => *child = Some(new_child),
        Err(e) => log::error!("Failed to launch settings UI: {}", e),
    }
}

fn stop_settings(child: &mut Option<Child>) {
    if let Some(mut running) = child.take() {
        if let Ok(None) = running.try_wait() {
            let _ = running.kill();
        }
        let _ = running.wait();
    }
}

#[cfg(windows)]
fn focus_process_window(pid: u32) {
    use std::ptr;
    use winapi::shared::minwindef::{BOOL, FALSE, LPARAM, TRUE};
    use winapi::shared::windef::HWND;
    use winapi::um::winuser::{
        EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow,
        ShowWindow, SW_RESTORE,
    };

    struct Search {
        pid: u32,
        hwnd: HWND,
    }

    unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let search = &mut *(lparam as *mut Search);
        let mut window_pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut window_pid);
        if window_pid == search.pid && IsWindowVisible(hwnd) != 0 {
            search.hwnd = hwnd;
            FALSE
        } else {
            TRUE
        }
    }

    let mut search = Search {
        pid,
        hwnd: ptr::null_mut(),
    };
    unsafe {
        EnumWindows(Some(callback), &mut search as *mut Search as LPARAM);
        if !search.hwnd.is_null() {
            if IsIconic(search.hwnd) != 0 {
                ShowWindow(search.hwnd, SW_RESTORE);
            }
            SetForegroundWindow(search.hwnd);
        }
    }
}

#[cfg(not(windows))]
fn focus_process_window(_pid: u32) {}
