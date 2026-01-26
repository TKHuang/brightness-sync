use crate::config::Config;
use crate::ddc::{calculate_target_brightness, DdcManager};
use anyhow::Result;
use parking_lot::RwLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Synchronization engine that polls source monitor and updates targets
pub struct SyncEngine {
    /// Shared configuration
    config: Arc<RwLock<Config>>,
    /// Whether the sync loop is running
    running: Arc<AtomicBool>,
    /// Whether sync is paused
    paused: Arc<AtomicBool>,
    /// Last known source brightness (for change detection)
    last_brightness: Arc<AtomicU8>,
    /// Handle to the sync thread
    thread_handle: Option<JoinHandle<()>>,
}

impl SyncEngine {
    /// Create a new sync engine with the given configuration
    pub fn new(config: Arc<RwLock<Config>>) -> Self {
        Self {
            config,
            running: Arc::new(AtomicBool::new(false)),
            paused: Arc::new(AtomicBool::new(false)),
            last_brightness: Arc::new(AtomicU8::new(255)), // Invalid value to force first sync
            thread_handle: None,
        }
    }

    /// Start the synchronization loop in a background thread
    pub fn start(&mut self) -> Result<()> {
        if self.running.load(Ordering::SeqCst) {
            log::warn!("Sync engine already running");
            return Ok(());
        }

        let config = Arc::clone(&self.config);
        let running = Arc::clone(&self.running);
        let paused = Arc::clone(&self.paused);
        let last_brightness = Arc::clone(&self.last_brightness);

        // Check if we should start paused
        if config.read().start_paused {
            paused.store(true, Ordering::SeqCst);
        }

        running.store(true, Ordering::SeqCst);

        let handle = thread::spawn(move || {
            sync_loop(config, running, paused, last_brightness);
        });

        self.thread_handle = Some(handle);
        log::info!("Sync engine started");
        Ok(())
    }

    /// Stop the synchronization loop
    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);

        if let Some(handle) = self.thread_handle.take() {
            // Give the thread a moment to finish
            let _ = handle.join();
        }

        log::info!("Sync engine stopped");
    }

    /// Pause synchronization (keeps thread alive but skips sync)
    pub fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
        log::info!("Sync paused");
    }

    /// Resume synchronization
    pub fn resume(&self) {
        self.paused.store(false, Ordering::SeqCst);
        // Reset last brightness to force immediate sync
        self.last_brightness.store(255, Ordering::SeqCst);
        log::info!("Sync resumed");
    }

    /// Check if currently paused
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    /// Check if the engine is running
    #[allow(dead_code)]
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Get the last known source brightness
    pub fn last_brightness(&self) -> Option<u8> {
        let val = self.last_brightness.load(Ordering::SeqCst);
        if val <= 100 {
            Some(val)
        } else {
            None
        }
    }

    /// Force an immediate sync cycle
    #[allow(dead_code)]
    pub fn force_sync(&self) {
        self.last_brightness.store(255, Ordering::SeqCst);
    }
}

impl Drop for SyncEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Main synchronization loop (runs in background thread)
fn sync_loop(
    config: Arc<RwLock<Config>>,
    running: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    last_brightness: Arc<AtomicU8>,
) {
    // Initialize DDC manager
    let mut ddc = match DdcManager::new() {
        Ok(d) => d,
        Err(e) => {
            log::error!("Failed to initialize DDC manager: {}", e);
            return;
        }
    };

    let mut consecutive_errors = 0u32;
    const MAX_CONSECUTIVE_ERRORS: u32 = 5;

    while running.load(Ordering::SeqCst) {
        // Get current config values
        let cfg = config.read().clone();
        let poll_interval = Duration::from_secs(cfg.poll_interval_secs as u64);

        // Sleep first (allows quick shutdown)
        thread::sleep(poll_interval);

        // Check if we should stop
        if !running.load(Ordering::SeqCst) {
            break;
        }

        // Skip if paused
        if paused.load(Ordering::SeqCst) {
            continue;
        }

        // Skip if no source configured
        let source_id = match &cfg.source_monitor {
            Some(id) => id.clone(),
            None => {
                log::trace!("No source monitor configured");
                continue;
            }
        };

        // Skip if no targets
        if cfg.targets.is_empty() {
            log::trace!("No target monitors configured");
            continue;
        }

        // Find source monitor
        let source = match ddc.find_monitor(&source_id) {
            Some(m) => m,
            None => {
                log::warn!("Source monitor not found: {}", source_id);
                consecutive_errors += 1;
                if consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
                    log::info!("Refreshing monitor list due to errors");
                    let _ = ddc.refresh();
                    consecutive_errors = 0;
                }
                continue;
            }
        };

        // Read source brightness
        let source_brightness = match ddc.get_brightness(&source) {
            Ok(b) => b,
            Err(e) => {
                log::warn!("Failed to read source brightness: {}", e);
                consecutive_errors += 1;
                if consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
                    let _ = ddc.refresh();
                    consecutive_errors = 0;
                }
                continue;
            }
        };

        // Reset error counter on successful read
        consecutive_errors = 0;

        // Check if brightness changed
        let last = last_brightness.load(Ordering::SeqCst);
        if source_brightness == last {
            log::trace!("Brightness unchanged at {}", source_brightness);
            continue;
        }

        log::debug!(
            "Source brightness changed: {} -> {}",
            if last <= 100 {
                last.to_string()
            } else {
                "?".to_string()
            },
            source_brightness
        );

        // Update last known value
        last_brightness.store(source_brightness, Ordering::SeqCst);

        // Apply to each target
        for target_cfg in &cfg.targets {
            let target = match ddc.find_monitor(&target_cfg.monitor_id) {
                Some(m) => m,
                None => {
                    log::warn!("Target monitor not found: {}", target_cfg.monitor_id);
                    continue;
                }
            };

            // Calculate target brightness with offset and scale
            let target_brightness = calculate_target_brightness(
                source_brightness,
                target_cfg.offset,
                target_cfg.scale,
            );

            // Apply brightness
            if let Err(e) = ddc.set_brightness(&target, target_brightness) {
                log::warn!("Failed to set brightness on {}: {}", target.name, e);
            } else {
                log::info!(
                    "Set {} brightness to {} (source: {}, offset: {}, scale: {:.1})",
                    target.name,
                    target_brightness,
                    source_brightness,
                    target_cfg.offset,
                    target_cfg.scale
                );
            }
        }
    }

    log::debug!("Sync loop exited");
}
