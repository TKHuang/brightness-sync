use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// Configuration for a target monitor
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TargetConfig {
    /// Monitor identifier (from DDC enumeration)
    pub monitor_id: String,
    /// Brightness offset (-100 to +100)
    #[serde(default)]
    pub offset: i8,
    /// Brightness scale factor (0.1 to 2.0)
    #[serde(default = "default_scale")]
    pub scale: f32,
}

fn default_scale() -> f32 {
    1.0
}

fn default_poll_interval() -> u32 {
    10
}

/// Tray icon text color presets
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TrayTextColor {
    #[default]
    White,
    Black,
    Yellow,
    Cyan,
}

impl TrayTextColor {
    /// Get RGBA values for the color
    pub fn rgba(&self) -> [u8; 4] {
        match self {
            TrayTextColor::White => [0xFF, 0xFF, 0xFF, 0xFF],
            TrayTextColor::Black => [0x00, 0x00, 0x00, 0xFF],
            TrayTextColor::Yellow => [0xFF, 0xEB, 0x3B, 0xFF],
            TrayTextColor::Cyan => [0x00, 0xBC, 0xD4, 0xFF],
        }
    }

    /// Display name for UI
    pub fn display_name(&self) -> &'static str {
        match self {
            TrayTextColor::White => "White",
            TrayTextColor::Black => "Black",
            TrayTextColor::Yellow => "Yellow",
            TrayTextColor::Cyan => "Cyan",
        }
    }

    /// All variants for iteration in UI
    pub const ALL: &'static [TrayTextColor] = &[
        TrayTextColor::White,
        TrayTextColor::Black,
        TrayTextColor::Yellow,
        TrayTextColor::Cyan,
    ];
}

/// Main application configuration
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// Source monitor identifier
    pub source_monitor: Option<String>,
    /// Target monitor configurations
    #[serde(default)]
    pub targets: Vec<TargetConfig>,
    /// Polling interval in seconds (1-60)
    #[serde(default = "default_poll_interval")]
    pub poll_interval_secs: u32,
    /// Whether to start with Windows
    #[serde(default)]
    pub start_with_windows: bool,
    /// Whether to start in paused state
    #[serde(default)]
    pub start_paused: bool,
    /// Tray icon text color
    #[serde(default)]
    pub tray_text_color: TrayTextColor,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            source_monitor: None,
            targets: Vec::new(),
            poll_interval_secs: 10,
            start_with_windows: false,
            start_paused: false,
            tray_text_color: TrayTextColor::default(),
        }
    }
}

impl Config {
    /// Get the configuration file path
    pub fn config_path() -> Result<PathBuf> {
        let proj_dirs = ProjectDirs::from("", "", "brightness-sync")
            .context("Failed to determine config directory")?;
        let config_dir = proj_dirs.config_dir();
        Ok(config_dir.join("config.toml"))
    }

    /// Load configuration from file, or return default if not found
    pub fn load() -> Result<Self> {
        let path = Self::config_path()?;

        if !path.exists() {
            log::info!("Config file not found, using defaults");
            return Ok(Self::default());
        }

        let content = fs::read_to_string(&path)
            .with_context(|| format!("Failed to read config from {:?}", path))?;

        let config: Config =
            toml::from_str(&content).with_context(|| "Failed to parse config file")?;

        // Validate and clamp values
        Ok(config.validated())
    }

    /// Save configuration to file
    pub fn save(&self) -> Result<()> {
        let path = Self::config_path()?;

        // Ensure directory exists
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create config directory {:?}", parent))?;
        }

        let content = toml::to_string_pretty(self).context("Failed to serialize config")?;

        fs::write(&path, content)
            .with_context(|| format!("Failed to write config to {:?}", path))?;

        log::info!("Config saved to {:?}", path);
        Ok(())
    }

    /// Validate and clamp configuration values to valid ranges
    pub fn validated(mut self) -> Self {
        // Clamp poll interval to 1-60 seconds
        self.poll_interval_secs = self.poll_interval_secs.clamp(1, 60);

        self.targets
            .retain(|t| self.source_monitor.as_ref() != Some(&t.monitor_id));
        // Validate target configs
        for target in &mut self.targets {
            target.offset = target.offset.clamp(-100, 100);
            target.scale = if target.scale.is_finite() {
                target.scale.clamp(0.1, 2.0)
            } else {
                1.0
            };
        }

        self
    }

    /// Add or update a target monitor configuration
    #[allow(dead_code)]
    pub fn set_target(&mut self, monitor_id: String, offset: i8, scale: f32) {
        if let Some(target) = self.targets.iter_mut().find(|t| t.monitor_id == monitor_id) {
            target.offset = offset.clamp(-100, 100);
            target.scale = scale.clamp(0.1, 2.0);
        } else {
            self.targets.push(TargetConfig {
                monitor_id,
                offset: offset.clamp(-100, 100),
                scale: scale.clamp(0.1, 2.0),
            });
        }
    }

    /// Remove a target monitor from configuration
    #[allow(dead_code)]
    pub fn remove_target(&mut self, monitor_id: &str) {
        self.targets.retain(|t| t.monitor_id != monitor_id);
    }

    /// Check if a monitor is configured as a target
    #[allow(dead_code)]
    pub fn is_target(&self, monitor_id: &str) -> bool {
        self.targets.iter().any(|t| t.monitor_id == monitor_id)
    }

    /// Get target config for a monitor
    pub fn get_target(&self, monitor_id: &str) -> Option<&TargetConfig> {
        self.targets.iter().find(|t| t.monitor_id == monitor_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config() {
        let config = Config::default();
        assert_eq!(config.poll_interval_secs, 10);
        assert!(!config.start_with_windows);
        assert!(config.targets.is_empty());
    }

    #[test]
    fn test_validation() {
        let mut config = Config::default();
        config.poll_interval_secs = 100; // Invalid
        config.targets.push(TargetConfig {
            monitor_id: "test".to_string(),
            offset: 127, // Invalid
            scale: 5.0,  // Invalid
        });

        let validated = config.validated();
        assert_eq!(validated.poll_interval_secs, 60);
        assert_eq!(validated.targets[0].offset, 100);
        assert_eq!(validated.targets[0].scale, 2.0);
    }

    #[test]
    fn validation_excludes_source_and_repairs_nan_scale() {
        let mut cfg = Config {
            source_monitor: Some("main".into()),
            ..Config::default()
        };
        cfg.set_target("main".into(), 0, 1.0);
        cfg.set_target("other".into(), 0, f32::NAN);
        let cfg = cfg.validated();
        assert!(!cfg.is_target("main"));
        assert_eq!(cfg.get_target("other").unwrap().scale, 1.0);
    }
}
