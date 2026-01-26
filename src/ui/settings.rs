use crate::config::{Config, TargetConfig, TrayTextColor};
use crate::ddc::{DdcManager, Monitor};
use egui;
use parking_lot::RwLock;
use std::sync::Arc;

/// Settings window using egui
pub struct SettingsWindow {
    config: Arc<RwLock<Config>>,
    monitors: Vec<Monitor>,
    selected_source: Option<String>,
    target_states: Vec<TargetState>,
    poll_interval: u32,
    start_with_windows: bool,
    tray_text_color: TrayTextColor,
    needs_refresh: bool,
    status_message: Option<(String, bool)>, // (message, is_error)
    should_close: bool,
}

/// UI state for a target monitor
struct TargetState {
    monitor_id: String,
    monitor_name: String,
    enabled: bool,
    offset: i8,
    scale: f32,
}

impl SettingsWindow {
    /// Create a new settings window
    pub fn new(config: Arc<RwLock<Config>>) -> Self {
        let cfg = config.read().clone();

        Self {
            config,
            monitors: Vec::new(),
            selected_source: cfg.source_monitor.clone(),
            target_states: Vec::new(),
            poll_interval: cfg.poll_interval_secs,
            start_with_windows: cfg.start_with_windows,
            tray_text_color: cfg.tray_text_color,
            needs_refresh: true,
            status_message: None,
            should_close: false,
        }
    }

    /// Refresh the monitor list
    fn refresh_monitors(&mut self) {
        match DdcManager::new() {
            Ok(ddc) => {
                self.monitors = ddc.get_monitors();
                self.rebuild_target_states();
                self.status_message = Some((
                    format!("Found {} monitors", self.monitors.len()),
                    false,
                ));
            }
            Err(e) => {
                self.status_message = Some((format!("Error: {}", e), true));
            }
        }
        self.needs_refresh = false;
    }

    /// Rebuild target states from current monitors and config
    fn rebuild_target_states(&mut self) {
        let cfg = self.config.read();
        let selected = self.selected_source.clone();

        self.target_states = self.monitors
            .iter()
            .filter(|m| selected.as_ref() != Some(&m.id))
            .map(|m| {
                let target_cfg = cfg.get_target(&m.id);
                TargetState {
                    monitor_id: m.id.clone(),
                    monitor_name: m.name.clone(),
                    enabled: target_cfg.is_some(),
                    offset: target_cfg.map(|t| t.offset).unwrap_or(0),
                    scale: target_cfg.map(|t| t.scale).unwrap_or(1.0),
                }
            })
            .collect();
    }

    /// Save current settings to config
    fn save_settings(&mut self) {
        let mut cfg = self.config.write();

        cfg.source_monitor = self.selected_source.clone();
        cfg.poll_interval_secs = self.poll_interval;
        cfg.start_with_windows = self.start_with_windows;
        cfg.tray_text_color = self.tray_text_color;

        // Update targets
        cfg.targets.clear();
        for state in &self.target_states {
            if state.enabled {
                cfg.targets.push(TargetConfig {
                    monitor_id: state.monitor_id.clone(),
                    offset: state.offset,
                    scale: state.scale,
                });
            }
        }

        // Save to file
        if let Err(e) = cfg.save() {
            self.status_message = Some((format!("Save failed: {}", e), true));
        } else {
            self.status_message = Some(("Settings saved".to_string(), false));
        }

        // Update auto-launch
        let start_with_windows = self.start_with_windows;
        drop(cfg); // Release lock before auto-launch
        if let Err(e) = update_auto_launch(start_with_windows) {
            log::warn!("Failed to update auto-launch: {}", e);
        }
    }

    /// Show the settings content directly (for use with CentralPanel)
    /// Returns true if close was requested
    pub fn show_content_with_close(&mut self, ui: &mut egui::Ui) -> bool {
        self.should_close = false;
        self.show_content(ui);
        self.should_close
    }

    /// Show window content
    fn show_content(&mut self, ui: &mut egui::Ui) {
        // Refresh on first show
        if self.needs_refresh {
            self.refresh_monitors();
        }

        // --- Header Section ---
        ui.vertical_centered(|ui| {
            ui.add_space(10.0);
            ui.heading(egui::RichText::new("Brightness Sync").size(24.0).strong());
            if let Some((msg, is_error)) = &self.status_message {
                let color = if *is_error { egui::Color32::from_rgb(255, 100, 100) } else { egui::Color32::from_rgb(100, 255, 100) };
                ui.label(egui::RichText::new(msg).color(color));
            } else {
                 ui.label(egui::RichText::new("Ready").color(egui::Color32::GRAY));
            }
            ui.add_space(10.0);
        });

        ui.separator();
        
        // Reserve 60px for footer (separator + buttons + spacing)
        let scroll_height = ui.available_height() - 60.0;
        egui::ScrollArea::vertical()
            .max_height(scroll_height.max(100.0))
            .show(ui, |ui| {
            ui.add_space(10.0);
            
            // --- Source Monitor Config ---
            ui.label(egui::RichText::new("SOURCE MONITOR").size(12.0).strong().color(egui::Color32::GRAY));
            ui.add_space(4.0);
            
            egui::Frame::group(ui.style())
                .rounding(egui::Rounding::same(8.0))
                .fill(ui.style().visuals.faint_bg_color)
                .stroke(egui::Stroke::new(1.0, ui.style().visuals.widgets.noninteractive.bg_fill))
                .inner_margin(12.0)
                .show(ui, |ui| {
                     // Source monitor selection
                    let monitor_options: Vec<(String, String)> = self.monitors
                        .iter()
                        .map(|m| (m.id.clone(), m.name.clone()))
                        .collect();

                    let selected_name = self.selected_source
                        .as_ref()
                        .and_then(|id| monitor_options.iter().find(|(mid, _)| mid == id))
                        .map(|(_, name)| name.as_str())
                        .unwrap_or("Select a monitor...");

                    let mut source_changed = false;
                    ui.horizontal(|ui| {
                        ui.label("Sync from:");
                        egui::ComboBox::from_id_salt("source_monitor")
                            .selected_text(selected_name)
                            .width(200.0)
                            .show_ui(ui, |ui| {
                                for (id, name) in &monitor_options {
                                    if ui.selectable_value(
                                        &mut self.selected_source,
                                        Some(id.clone()),
                                        name,
                                    ).changed() {
                                        source_changed = true;
                                    }
                                }
                            });
                    });
                     if source_changed {
                        self.rebuild_target_states();
                    }
                });

            ui.add_space(20.0);

            // --- Target Monitors ---
            ui.horizontal(|ui| {
                 ui.label(egui::RichText::new("TARGET MONITORS").size(12.0).strong().color(egui::Color32::GRAY));
                 ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                     if ui.button("↻ Refresh").clicked() {
                         self.refresh_monitors();
                     }
                 });
            });
            ui.add_space(4.0);

            if self.target_states.is_empty() {
                 ui.vertical_centered(|ui| { ui.label("No other monitors connected."); });
            } else {
                for state in &mut self.target_states {
                    egui::Frame::group(ui.style())
                        .rounding(egui::Rounding::same(8.0))
                        .fill(if state.enabled { ui.style().visuals.window_fill() } else { ui.style().visuals.faint_bg_color })
                        .stroke(egui::Stroke::new(1.0, if state.enabled { ui.style().visuals.selection.bg_fill } else { ui.style().visuals.widgets.noninteractive.bg_fill }))
                        .inner_margin(12.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let checkbox = ui.checkbox(&mut state.enabled, egui::RichText::new(&state.monitor_name).strong().size(16.0));
                                if checkbox.changed() && state.enabled {
                                    // Maybe animate?
                                }
                            });
                            
                            if state.enabled {
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    ui.label("Brightness Offset:");
                                    ui.add(egui::Slider::new(&mut state.offset, -100..=100).suffix("%"));
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Brightness Scale:");
                                    ui.add(egui::Slider::new(&mut state.scale, 0.1..=2.0).fixed_decimals(1).suffix("x"));
                                });
                            }
                        });
                    ui.add_space(8.0);
                }
            }

            ui.add_space(20.0);

            // --- App Settings ---
            ui.label(egui::RichText::new("PREFERENCES").size(12.0).strong().color(egui::Color32::GRAY));
            ui.add_space(4.0);

            egui::Frame::group(ui.style())
                .rounding(egui::Rounding::same(8.0))
                .fill(ui.style().visuals.faint_bg_color)
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Polling Rate:");
                        ui.add(egui::Slider::new(&mut self.poll_interval, 1..=60).suffix(" sec"));
                    });
                    ui.add_space(4.0);
                    ui.checkbox(&mut self.start_with_windows, "Start with Windows");
                });

            ui.add_space(20.0);

            // --- Tray Icon Settings ---
            ui.label(egui::RichText::new("TRAY ICON").size(12.0).strong().color(egui::Color32::GRAY));
            ui.add_space(4.0);

            egui::Frame::group(ui.style())
                .rounding(egui::Rounding::same(8.0))
                .fill(ui.style().visuals.faint_bg_color)
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Text Color:");

                        egui::ComboBox::from_id_salt("tray_text_color")
                            .selected_text(self.tray_text_color.display_name())
                            .show_ui(ui, |ui| {
                                for &color in TrayTextColor::ALL {
                                    ui.selectable_value(
                                        &mut self.tray_text_color,
                                        color,
                                        color.display_name(),
                                    );
                                }
                            });

                        ui.add_space(20.0);
                        ui.label("Preview:");
                        self.draw_icon_preview(ui, 32.0);
                    });
                });

            ui.add_space(20.0);
        });
        
        ui.separator();
        ui.add_space(10.0);

        // --- Footer Buttons ---
        ui.horizontal(|ui| {
             ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let save_btn = ui.button(egui::RichText::new("Save & Hide").strong().size(14.0))
                    .on_hover_text("Save settings and minimize to tray");
                    
                if save_btn.clicked() {
                    self.save_settings();
                    self.should_close = true;
                }
                
                if ui.button("Apply").clicked() {
                    self.save_settings();
                }
            });
        });
        ui.add_space(10.0);
    }

    /// Draw a live preview of the tray icon
    fn draw_icon_preview(&self, ui: &mut egui::Ui, size: f32) {
        let (rect, _response) = ui.allocate_exact_size(
            egui::vec2(size, size),
            egui::Sense::hover(),
        );

        // Background circle (green for preview - active state)
        let bg_color = egui::Color32::from_rgb(0x4C, 0xAF, 0x50);
        ui.painter().circle_filled(rect.center(), size / 2.0 - 1.0, bg_color);

        // Text color from settings
        let text_rgba = self.tray_text_color.rgba();
        let text_color = egui::Color32::from_rgb(text_rgba[0], text_rgba[1], text_rgba[2]);

        // Draw "85" as sample text
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "85",
            egui::FontId::proportional(size * 0.4),
            text_color,
        );
    }
}

/// Update Windows auto-launch setting
fn update_auto_launch(enable: bool) -> anyhow::Result<()> {
    let auto_launch = auto_launch::AutoLaunchBuilder::new()
        .set_app_name("brightness-sync")
        .set_app_path(&std::env::current_exe()?.to_string_lossy())
        .build()?;

    if enable {
        if !auto_launch.is_enabled()? {
            auto_launch.enable()?;
            log::info!("Auto-launch enabled");
        }
    } else if auto_launch.is_enabled()? {
        auto_launch.disable()?;
        log::info!("Auto-launch disabled");
    }

    Ok(())
}
