use anyhow::{Context, Result};
use ddc_hi::{Ddc, Display};
use std::fmt;

/// VCP code for brightness (luminance)
const VCP_BRIGHTNESS: u8 = 0x10;

/// Represents a DDC/CI capable monitor
#[derive(Debug, Clone)]
pub struct Monitor {
    /// Unique identifier for this monitor
    pub id: String,
    /// Human-readable display name
    pub name: String,
    /// Index in the display list (used for DDC operations)
    index: usize,
}

impl fmt::Display for Monitor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.name)
    }
}

impl Monitor {
    /// Create a monitor from a ddc-hi Display
    fn from_display(display: &Display, index: usize) -> Self {
        let info = &display.info;

        // Create a unique ID from available info
        let id = format!(
            "{}-{}-{}",
            info.backend,
            info.id,
            index
        );

        // Create a friendly name
        let name = if let Some(ref model) = info.model_name {
            if let Some(ref mfg) = info.manufacturer_id {
                format!("{} {} ({})", mfg, model, info.backend)
            } else {
                format!("{} ({})", model, info.backend)
            }
        } else {
            format!("Display {} ({})", index + 1, info.backend)
        };

        Self { id, name, index }
    }
}

/// Manager for DDC/CI monitor operations
pub struct DdcManager {
    displays: Vec<Display>,
}

impl DdcManager {
    /// Create a new DDC manager and enumerate monitors
    pub fn new() -> Result<Self> {
        let displays = Display::enumerate();
        log::info!("Found {} DDC-capable displays", displays.len());
        Ok(Self { displays })
    }

    /// Refresh the list of monitors
    pub fn refresh(&mut self) -> Result<()> {
        self.displays = Display::enumerate();
        log::info!("Refreshed: {} DDC-capable displays", self.displays.len());
        Ok(())
    }

    /// Get list of all detected monitors
    pub fn get_monitors(&self) -> Vec<Monitor> {
        self.displays
            .iter()
            .enumerate()
            .map(|(i, d)| Monitor::from_display(d, i))
            .collect()
    }

    /// Find a monitor by its ID
    pub fn find_monitor(&self, id: &str) -> Option<Monitor> {
        self.get_monitors().into_iter().find(|m| m.id == id)
    }

    /// Get the current brightness of a monitor (0-100)
    pub fn get_brightness(&mut self, monitor: &Monitor) -> Result<u8> {
        let display = self.displays
            .get_mut(monitor.index)
            .context("Monitor index out of range")?;

        let handle = &mut display.handle;

        let value = handle
            .get_vcp_feature(VCP_BRIGHTNESS)
            .with_context(|| format!("Failed to read brightness from {}", monitor.name))?;

        // VCP returns current and max values, normalize to 0-100
        let brightness = if value.maximum() > 0 {
            ((value.value() as u32 * 100) / value.maximum() as u32).min(100) as u8
        } else {
            value.value().min(100) as u8
        };

        log::trace!("Read brightness {} from {}", brightness, monitor.name);
        Ok(brightness.min(100))
    }

    /// Set the brightness of a monitor (0-100)
    pub fn set_brightness(&mut self, monitor: &Monitor, brightness: u8) -> Result<()> {
        let brightness = brightness.min(100);

        let display = self.displays
            .get_mut(monitor.index)
            .context("Monitor index out of range")?;

        let handle = &mut display.handle;

        // First get the max value to scale properly
        let current = handle
            .get_vcp_feature(VCP_BRIGHTNESS)
            .with_context(|| format!("Failed to read brightness max from {}", monitor.name))?;

        // Scale 0-100 to the monitor's actual range
        let scaled_value = if current.maximum() > 0 {
            ((brightness as u32 * current.maximum() as u32) / 100) as u16
        } else {
            brightness as u16
        };

        handle
            .set_vcp_feature(VCP_BRIGHTNESS, scaled_value)
            .with_context(|| format!("Failed to set brightness on {}", monitor.name))?;

        log::debug!("Set brightness {} on {}", brightness, monitor.name);
        Ok(())
    }
}

/// Calculate target brightness from source with offset and scale
pub fn calculate_target_brightness(source: u8, offset: i8, scale: f32) -> u8 {
    let scaled = (source as f32) * scale;
    let with_offset = scaled + (offset as f32);
    with_offset.round().clamp(0.0, 100.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_calculate_brightness() {
        // No modification
        assert_eq!(calculate_target_brightness(50, 0, 1.0), 50);

        // Positive offset
        assert_eq!(calculate_target_brightness(50, 10, 1.0), 60);

        // Negative offset
        assert_eq!(calculate_target_brightness(50, -10, 1.0), 40);

        // Scale up
        assert_eq!(calculate_target_brightness(50, 0, 1.5), 75);

        // Scale down
        assert_eq!(calculate_target_brightness(50, 0, 0.5), 25);

        // Combined
        assert_eq!(calculate_target_brightness(50, 10, 1.2), 70);

        // Clamping at max
        assert_eq!(calculate_target_brightness(100, 50, 1.0), 100);

        // Clamping at min
        assert_eq!(calculate_target_brightness(10, -50, 1.0), 0);
    }
}
