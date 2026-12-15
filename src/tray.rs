use crate::config::TrayTextColor;
use anyhow::Result;
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

mod badge;

/// Tray icon status for display
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrayStatus {
    /// Active sync with brightness value (0-100)
    Active(u8),
    /// Paused with last known brightness (0-100)
    Paused(Option<u8>),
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
        let icon = badge::icon(TrayStatus::Active(0), TrayTextColor::Black)?;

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
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::DoubleClick {
                button: tray_icon::MouseButton::Left,
                ..
            } = event
            {
                return Some(TrayMsg::DoubleClick);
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
        let tooltip = match status {
            TrayStatus::Active(b) => format!("Brightness Sync · {b}%"),
            TrayStatus::Paused(Some(b)) => format!("Brightness Sync · Paused · {b}%"),
            TrayStatus::Paused(None) => "Brightness Sync · Paused".into(),
            TrayStatus::Error => "Brightness Sync · Cannot read brightness".into(),
        };
        self.update_pause_menu(matches!(status, TrayStatus::Paused(_)));
        match badge::icon(status, text_color) {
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
}
