use crate::config::Config;
use crate::ddc::{calculate_target_brightness, DdcManager, Monitor};
use anyhow::Result;
use parking_lot::RwLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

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

/// State for a single target monitor's ongoing brightness transition
struct TransitionTarget {
    monitor: Monitor,
    /// Brightness when this transition started (where we're coming from)
    start_brightness: f32,
    /// Desired final brightness
    end_brightness: u8,
}

/// Active transition state shared across tick iterations
struct Transition {
    targets: Vec<TransitionTarget>,
    start_time: Instant,
    duration: Duration,
}

impl Transition {
    /// Progress factor 0.0..=1.0 based on elapsed time
    fn progress(&self) -> f32 {
        let elapsed = self.start_time.elapsed().as_secs_f32();
        (elapsed / self.duration.as_secs_f32()).clamp(0.0, 1.0)
    }

    fn is_complete(&self) -> bool {
        self.start_time.elapsed() >= self.duration
    }

    /// Calculate current interpolated brightness for a target
    fn interpolated(start: f32, end: u8, t: f32) -> u8 {
        (start + (end as f32 - start) * t).round().clamp(0.0, 100.0) as u8
    }
}

/// Tick interval used during active transitions (200ms for smooth stepping)
const TRANSITION_TICK: Duration = Duration::from_millis(200);

/// Duration of smooth brightness transitions
const TRANSITION_DURATION: Duration = Duration::from_secs(3);

/// Main synchronization loop (runs in background thread)
///
/// Sleeps for the full poll interval when idle. During active transitions,
/// switches to fast 200ms ticks for smooth brightness stepping. Source is
/// polled whenever a tick coincides with the poll schedule; transitions are
/// cancelled/retargeted immediately when the source brightness changes.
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

    let mut last_poll = Instant::now();
    let mut transition: Option<Transition> = None;
    // Brightness value most recently sent to each target (by monitor id).
    // Used as the start point when retargeting mid-transition so we don't
    // need an extra DDC read.
    let mut last_set: std::collections::HashMap<String, u8> = std::collections::HashMap::new();

    while running.load(Ordering::SeqCst) {
        // Adaptive sleep: fast ticks during transitions, poll_interval when idle
        let cfg = config.read().clone();
        let poll_interval = Duration::from_secs(cfg.poll_interval_secs as u64);

        let sleep_dur = if transition.is_some() {
            TRANSITION_TICK
        } else {
            // Sleep until next poll, but cap so we stay responsive to stop/pause
            let until_next_poll = poll_interval
                .checked_sub(last_poll.elapsed())
                .unwrap_or(Duration::ZERO);
            // Don't sleep longer than 1s so shutdown stays responsive
            until_next_poll.min(Duration::from_secs(1))
        };

        thread::sleep(sleep_dur);

        if !running.load(Ordering::SeqCst) {
            break;
        }

        // Skip everything if paused — also clear any running transition
        if paused.load(Ordering::SeqCst) {
            transition = None;
            continue;
        }

        // --- Poll source on schedule ---
        if last_poll.elapsed() >= poll_interval {
            last_poll = Instant::now();

            let source_id = match &cfg.source_monitor {
                Some(id) => id.clone(),
                None => {
                    log::trace!("No source monitor configured");
                    continue;
                }
            };

            if cfg.targets.is_empty() {
                log::trace!("No target monitors configured");
                continue;
            }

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

            consecutive_errors = 0;

            let last = last_brightness.load(Ordering::SeqCst);
            if source_brightness == last {
                log::trace!("Brightness unchanged at {}", source_brightness);
                // Don't continue — still need to advance any active transition below
            } else {
                log::debug!(
                    "Source brightness changed: {} -> {}",
                    if last <= 100 {
                        last.to_string()
                    } else {
                        "?".to_string()
                    },
                    source_brightness
                );
                last_brightness.store(source_brightness, Ordering::SeqCst);

                // Build new transition — replaces any in-progress one
                let mut targets = Vec::new();
                for target_cfg in &cfg.targets {
                    let target = match ddc.find_monitor(&target_cfg.monitor_id) {
                        Some(m) => m,
                        None => {
                            log::warn!("Target monitor not found: {}", target_cfg.monitor_id);
                            continue;
                        }
                    };

                    let end_brightness = calculate_target_brightness(
                        source_brightness,
                        target_cfg.offset,
                        target_cfg.scale,
                    );

                    // Start from last value we sent (avoids DDC read + smooth retarget)
                    // If we haven't sent anything yet, read from the monitor
                    let start_brightness = if let Some(&last_val) = last_set.get(&target.id) {
                        last_val as f32
                    } else {
                        match ddc.get_brightness(&target) {
                            Ok(b) => b as f32,
                            Err(e) => {
                                log::warn!("Failed to read brightness from {}: {}", target.name, e);
                                continue;
                            }
                        }
                    };

                    // If already at target, skip this monitor
                    if (start_brightness - end_brightness as f32).abs() < 0.5 {
                        continue;
                    }

                    log::info!(
                        "Transitioning {} from {:.0} to {} over {:.1}s (source: {}, offset: {}, scale: {:.1})",
                        target.name,
                        start_brightness,
                        end_brightness,
                        TRANSITION_DURATION.as_secs_f32(),
                        source_brightness,
                        target_cfg.offset,
                        target_cfg.scale
                    );

                    targets.push(TransitionTarget {
                        monitor: target,
                        start_brightness,
                        end_brightness,
                    });
                }

                if targets.is_empty() {
                    transition = None;
                } else {
                    transition = Some(Transition {
                        targets,
                        start_time: Instant::now(),
                        duration: TRANSITION_DURATION,
                    });
                }
            }
        }

        // --- Advance active transition ---
        if let Some(ref active) = transition {
            let t = active.progress();
            for tt in &active.targets {
                let value = Transition::interpolated(tt.start_brightness, tt.end_brightness, t);
                if let Err(e) = ddc.set_brightness(&tt.monitor, value) {
                    log::warn!("Failed to set brightness on {}: {}", tt.monitor.name, e);
                } else {
                    log::trace!(
                        "Transition {:.0}%: {} brightness = {}",
                        t * 100.0,
                        tt.monitor.name,
                        value
                    );
                    last_set.insert(tt.monitor.id.clone(), value);
                }
            }

            if active.is_complete() {
                log::debug!("Transition complete");
                transition = None;
            }
        }
    }

    log::debug!("Sync loop exited");
}
