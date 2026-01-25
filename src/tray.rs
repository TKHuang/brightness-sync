use anyhow::Result;
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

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

    /// Update the pause menu item text and icon
    pub fn set_paused(&self, paused: bool) {
        let text = if paused { "Resume" } else { "Pause" };
        self.menu_pause.set_text(text);

        // Update icon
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
