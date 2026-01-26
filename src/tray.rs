use crate::config::TrayTextColor;
use anyhow::Result;
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

// Background colors for different states
const BG_ACTIVE: [u8; 4] = [0x4C, 0xAF, 0x50, 0xFF]; // Material Green
const BG_PAUSED: [u8; 4] = [0xFF, 0x98, 0x00, 0xFF]; // Material Orange
const BG_ERROR: [u8; 4] = [0xF4, 0x43, 0x36, 0xFF]; // Material Red

/// Tray icon status for display
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrayStatus {
    /// Active sync with brightness value (0-100)
    Active(u8),
    /// Paused with last known brightness (0-100)
    Paused(u8),
    /// Error state (cannot read source brightness)
    Error,
}

/// Events from the system tray logic
#[derive(Debug, Clone)]
pub enum TrayMsg {
    /// User wants to open settings (from menu)
    OpenSettings,
    /// User wants to toggle pause/resume (from menu)
    TogglePause,
    /// User wants to exit the application (from menu)
    Exit,
    /// Tray icon was double-clicked
    DoubleClick,
}

/// Menu item IDs
mod menu_ids {
    pub const SETTINGS: &str = "settings";
    pub const PAUSE: &str = "pause";
    pub const EXIT: &str = "exit";
}

/// System tray manager
///
/// # Event Handling
/// Uses tray-icon's global receivers (`MenuEvent::receiver()`, `TrayIconEvent::receiver()`)
/// instead of callback-based handlers. This approach is more reliable with GUI frameworks
/// like eframe that have their own event loops.
///
/// **Important:** These receivers are global singletons. Only one component in the
/// application should poll them to avoid event stealing.
pub struct TrayManager {
    #[allow(dead_code)]
    tray_icon: TrayIcon,
    #[allow(dead_code)]
    menu: Menu,
    #[allow(dead_code)]
    menu_settings: MenuItem,
    menu_pause: MenuItem,
    #[allow(dead_code)]
    menu_exit: MenuItem,
}

impl TrayManager {
    /// Create and show the system tray icon
    pub fn new() -> Result<Self> {
        // Create menu items
        let menu_settings = MenuItem::with_id(menu_ids::SETTINGS, "Settings...", true, None);
        let menu_pause = MenuItem::with_id(menu_ids::PAUSE, "Pause", true, None);
        let menu_exit = MenuItem::with_id(menu_ids::EXIT, "Exit", true, None);

        // Build menu
        let menu = Menu::new();
        menu.append(&menu_settings)?;
        menu.append(&menu_pause)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&menu_exit)?;

        // Create tray icon
        let icon = create_default_icon()?;

        let tray_icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu.clone()))
            .with_tooltip("Brightness Sync")
            .with_icon(icon)
            .build()?;

        log::info!("Tray icon created successfully");

        Ok(Self {
            tray_icon,
            menu,
            menu_settings,
            menu_pause,
            menu_exit,
        })
    }

    /// Try to receive a tray message (non-blocking)
    /// Uses tray-icon's built-in receivers for reliable event delivery
    pub fn try_recv(&self) -> Option<TrayMsg> {
        // Check for menu events using tray-icon's receiver
        match MenuEvent::receiver().try_recv() {
            Ok(event) => {
                log::info!("MenuEvent received: id={}", event.id.0);
                let msg = match event.id.0.as_str() {
                    menu_ids::SETTINGS => TrayMsg::OpenSettings,
                    menu_ids::PAUSE => TrayMsg::TogglePause,
                    menu_ids::EXIT => TrayMsg::Exit,
                    other => {
                        log::warn!("Unknown menu id: {}", other);
                        return None;
                    }
                };
                return Some(msg);
            }
            Err(e) => {
                // Empty is normal, Disconnected is an error
                if !e.is_empty() {
                    log::error!("MenuEvent receiver disconnected!");
                }
            }
        }

        // Check for tray icon events (only double-click opens settings)
        match TrayIconEvent::receiver().try_recv() {
            Ok(event) => {
                log::debug!("TrayIconEvent received: {:?}", event);
                match event {
                    TrayIconEvent::DoubleClick { button, .. } => {
                        // Only respond to left double-click
                        if button == tray_icon::MouseButton::Left {
                            return Some(TrayMsg::DoubleClick);
                        }
                    }
                    // Ignore single clicks - they just select the icon
                    _ => {}
                }
            }
            Err(e) => {
                // Empty is normal, Disconnected is an error
                if !e.is_empty() {
                    log::error!("TrayIconEvent receiver disconnected!");
                }
            }
        }

        None
    }

    /// Update the pause menu item text
    fn update_pause_menu(&self, paused: bool) {
        let text = if paused { "Resume" } else { "Pause" };
        self.menu_pause.set_text(text);
    }

    /// Update the tray icon with current status and brightness
    pub fn update_status(&self, status: TrayStatus, text_color: TrayTextColor) {
        let (bg_color, text, tooltip, paused) = match status {
            TrayStatus::Active(b) => (
                BG_ACTIVE,
                format!("{}", b),
                format!("Brightness Sync - {}", b),
                false,
            ),
            TrayStatus::Paused(b) => (
                BG_PAUSED,
                format!("{}", b),
                format!("Brightness Sync - Paused ({})", b),
                true,
            ),
            TrayStatus::Error => (
                BG_ERROR,
                "??".to_string(),
                "Brightness Sync - Error".to_string(),
                false,
            ),
        };

        // Update pause menu text
        self.update_pause_menu(paused);

        // Update icon
        match create_icon_with_text(&text, bg_color, text_color.rgba()) {
            Ok(icon) => {
                if let Err(e) = self.tray_icon.set_icon(Some(icon)) {
                    log::error!("Failed to update tray icon: {}", e);
                }
            }
            Err(e) => {
                log::error!("Failed to create icon: {}", e);
            }
        }

        // Update tooltip
        if let Err(e) = self.tray_icon.set_tooltip(Some(&tooltip)) {
            log::error!("Failed to update tooltip: {}", e);
        }
    }

    /// Update the pause menu item text and icon (legacy method for compatibility)
    #[allow(dead_code)]
    pub fn set_paused(&self, paused: bool) {
        self.update_pause_menu(paused);

        // Update icon (without text for legacy compatibility)
        let icon_res = if paused {
            create_paused_icon()
        } else {
            create_default_icon()
        };

        if let Ok(icon) = icon_res {
            if let Err(e) = self.tray_icon.set_icon(Some(icon)) {
                log::error!("Failed to update tray icon: {}", e);
            }
        }
    }
}

/// Create a simple colored icon
fn create_default_icon() -> Result<Icon> {
    let size = 32u32;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);

    for y in 0..size {
        for x in 0..size {
            let cx = size / 2;
            let cy = size / 2;
            let dx = x as i32 - cx as i32;
            let dy = y as i32 - cy as i32;
            let dist = ((dx * dx + dy * dy) as f32).sqrt();

            if dist <= (size / 2 - 2) as f32 {
                rgba.extend_from_slice(&[0x4C, 0xAF, 0x50, 0xFF]); // Material Green
            } else if dist <= (size / 2) as f32 {
                rgba.extend_from_slice(&[0x38, 0x8E, 0x3C, 0xFF]);
            } else {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }

    Icon::from_rgba(rgba, size, size).map_err(|e| anyhow::anyhow!("Failed to create icon: {}", e))
}

/// Create a paused icon (orange/yellow)
#[allow(dead_code)]
fn create_paused_icon() -> Result<Icon> {
    let size = 32u32;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);

    for y in 0..size {
        for x in 0..size {
            let cx = size / 2;
            let cy = size / 2;
            let dx = x as i32 - cx as i32;
            let dy = y as i32 - cy as i32;
            let dist = ((dx * dx + dy * dy) as f32).sqrt();

            if dist <= (size / 2 - 2) as f32 {
                rgba.extend_from_slice(&[0xFF, 0x98, 0x00, 0xFF]); // Material Orange
            } else if dist <= (size / 2) as f32 {
                rgba.extend_from_slice(&[0xF5, 0x7C, 0x00, 0xFF]);
            } else {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }

    Icon::from_rgba(rgba, size, size).map_err(|e| anyhow::anyhow!("Failed to create icon: {}", e))
}

/// Create icon with text overlay using embedded bitmap font
fn create_icon_with_text(text: &str, bg_color: [u8; 4], text_color: [u8; 4]) -> Result<Icon> {
    let size = 16u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];

    // Draw filled circle background
    draw_circle(&mut rgba, size, bg_color);

    // Draw text centered
    draw_text(&mut rgba, size, text, text_color);

    Icon::from_rgba(rgba, size, size).map_err(|e| anyhow::anyhow!("Failed to create icon: {}", e))
}

/// Draw filled circle on RGBA buffer
fn draw_circle(rgba: &mut [u8], size: u32, color: [u8; 4]) {
    let cx = size as f32 / 2.0;
    let cy = size as f32 / 2.0;
    let radius = (size as f32 / 2.0) - 1.0;

    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - cx + 0.5;
            let dy = y as f32 - cy + 0.5;
            let dist = (dx * dx + dy * dy).sqrt();

            let idx = ((y * size + x) * 4) as usize;
            if dist <= radius {
                rgba[idx..idx + 4].copy_from_slice(&color);
            }
        }
    }
}

/// Draw centered text using embedded 5x7 bitmap font
fn draw_text(rgba: &mut [u8], size: u32, text: &str, color: [u8; 4]) {
    let char_width: usize = 5;
    let char_height: usize = 7;
    let spacing: usize = 1;

    // Calculate text dimensions
    let text_len = text.len();
    let text_width = text_len * char_width + (text_len.saturating_sub(1)) * spacing;
    let start_x = (size as usize).saturating_sub(text_width) / 2;
    let start_y = (size as usize).saturating_sub(char_height) / 2;

    for (i, ch) in text.chars().enumerate() {
        let glyph = get_glyph(ch);
        let x_offset = start_x + i * (char_width + spacing);
        draw_glyph(rgba, size, glyph, x_offset, start_y, color);
    }
}

/// Draw a single glyph at the specified position
fn draw_glyph(rgba: &mut [u8], size: u32, glyph: [u8; 7], x_offset: usize, y_offset: usize, color: [u8; 4]) {
    for (row, &bits) in glyph.iter().enumerate() {
        let y = y_offset + row;
        if y >= size as usize {
            continue;
        }
        for col in 0..5 {
            let x = x_offset + col;
            if x >= size as usize {
                continue;
            }
            // Check if pixel is set (MSB first)
            if (bits >> (4 - col)) & 1 == 1 {
                let idx = (y * size as usize + x) * 4;
                if idx + 4 <= rgba.len() {
                    rgba[idx..idx + 4].copy_from_slice(&color);
                }
            }
        }
    }
}

/// Get 5x7 bitmap glyph for a character (extra bold style with thick strokes)
fn get_glyph(ch: char) -> [u8; 7] {
    match ch {
        '0' => [
            0b01110,
            0b11111,
            0b11011,
            0b11011,
            0b11011,
            0b11111,
            0b01110,
        ],
        '1' => [
            0b01100,
            0b11100,
            0b01100,
            0b01100,
            0b01100,
            0b01100,
            0b11110,
        ],
        '2' => [
            0b11110,
            0b11111,
            0b00011,
            0b01110,
            0b11100,
            0b11111,
            0b11111,
        ],
        '3' => [
            0b11110,
            0b11111,
            0b00011,
            0b01110,
            0b00011,
            0b11111,
            0b11110,
        ],
        '4' => [
            0b11011,
            0b11011,
            0b11011,
            0b11111,
            0b11111,
            0b00011,
            0b00011,
        ],
        '5' => [
            0b11111,
            0b11111,
            0b11000,
            0b11110,
            0b00011,
            0b11111,
            0b11110,
        ],
        '6' => [
            0b01111,
            0b11111,
            0b11000,
            0b11110,
            0b11011,
            0b11111,
            0b01110,
        ],
        '7' => [
            0b11111,
            0b11111,
            0b00011,
            0b00110,
            0b01100,
            0b01100,
            0b01100,
        ],
        '8' => [
            0b01110,
            0b11111,
            0b11011,
            0b01110,
            0b11011,
            0b11111,
            0b01110,
        ],
        '9' => [
            0b01110,
            0b11111,
            0b11011,
            0b01111,
            0b00011,
            0b11111,
            0b11110,
        ],
        '?' => [
            0b01110,
            0b11111,
            0b00011,
            0b00110,
            0b00110,
            0b00000,
            0b00110,
        ],
        _ => [0; 7], // Empty glyph for unknown characters
    }
}
