use crate::config::{Config, TargetConfig};
use crate::ddc::{calculate_target_brightness, DdcManager};
use anyhow::{Context, Result};
use parking_lot::RwLock;
use std::collections::HashMap;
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
    /// Request to re-read every target and resync on the next cycle
    resync: Arc<AtomicBool>,
    /// Last known source brightness (255 = unknown)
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
            resync: Arc::new(AtomicBool::new(false)),
            last_brightness: Arc::new(AtomicU8::new(255)),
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
        let resync = Arc::clone(&self.resync);
        let last_brightness = Arc::clone(&self.last_brightness);

        if config.read().start_paused {
            paused.store(true, Ordering::SeqCst);
        }

        running.store(true, Ordering::SeqCst);

        let handle = thread::spawn(move || {
            sync_loop(config, running, paused, resync, last_brightness);
        });

        self.thread_handle = Some(handle);
        log::info!("Sync engine started");
        Ok(())
    }

    /// Stop the synchronization loop
    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);

        if let Some(handle) = self.thread_handle.take() {
            let _ = handle.join();
        }

        log::info!("Sync engine stopped");
    }

    /// Pause synchronization (keeps thread alive but skips sync)
    pub fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
        log::info!("Sync paused");
    }

    /// Resume synchronization and resync every target immediately
    pub fn resume(&self) {
        self.resync.store(true, Ordering::SeqCst);
        self.paused.store(false, Ordering::SeqCst);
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

    /// Force an immediate sync cycle that re-reads every target
    #[allow(dead_code)]
    pub fn force_sync(&self) {
        self.resync.store(true, Ordering::SeqCst);
    }
}

impl Drop for SyncEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Tick interval used during active transitions (200ms for smooth stepping)
const TRANSITION_TICK: Duration = Duration::from_millis(200);

/// Duration of smooth brightness transitions
const TRANSITION_DURATION: Duration = Duration::from_secs(3);

/// Longest idle sleep, keeps stop/pause/resume/settings changes responsive
const IDLE_TICK: Duration = Duration::from_millis(250);

/// Shortest sleep between loop iterations, so the loop can never busy-spin
const MIN_SLEEP: Duration = Duration::from_millis(20);

/// Failed poll cycles before the monitor list is re-enumerated
const MAX_CONSECUTIVE_ERRORS: u32 = 5;

/// Brightness access by monitor id. Monitors are looked up on every call so
/// a re-enumeration never leaves a stale display index behind.
trait Displays {
    fn read(&mut self, id: &str) -> Result<u8>;
    fn write(&mut self, id: &str, value: u8) -> Result<()>;
    fn rescan(&mut self);
}

impl Displays for DdcManager {
    fn read(&mut self, id: &str) -> Result<u8> {
        let monitor = self
            .find_monitor(id)
            .with_context(|| format!("Monitor not found: {}", id))?;
        self.get_brightness(&monitor)
    }

    fn write(&mut self, id: &str, value: u8) -> Result<()> {
        let monitor = self
            .find_monitor(id)
            .with_context(|| format!("Monitor not found: {}", id))?;
        self.set_brightness(&monitor, value)
    }

    fn rescan(&mut self) {
        if let Err(e) = self.refresh() {
            log::warn!("Failed to refresh monitor list: {}", e);
        }
    }
}

/// One target monitor's ongoing brightness transition
struct TargetTransition {
    start: f32,
    end: u8,
    started: Instant,
}

impl TargetTransition {
    /// Brightness to show at `now`, and whether the transition is finished.
    /// Once finished the value is exactly `end`.
    fn value_at(&self, now: Instant) -> (u8, bool) {
        let elapsed = now.saturating_duration_since(self.started).as_secs_f32();
        let t = elapsed / TRANSITION_DURATION.as_secs_f32();
        if t >= 1.0 {
            (self.end, true)
        } else {
            let value = self.start + (self.end as f32 - self.start) * t;
            (value.round().clamp(0.0, 100.0) as u8, false)
        }
    }
}

fn poll_interval(cfg: &Config) -> Duration {
    Duration::from_secs(cfg.poll_interval_secs.max(1) as u64)
}

/// Sync state owned by the background loop
struct SyncState {
    /// Active transitions keyed by target monitor id
    transitions: HashMap<String, TargetTransition>,
    /// Last brightness confirmed on each target (successful read or write)
    known: HashMap<String, u8>,
    /// Source and targets the current transitions were planned with
    applied: Option<(Option<String>, Vec<TargetConfig>)>,
    /// When the source was last polled; `None` means poll now
    last_poll: Option<Instant>,
    /// Forget `known` and re-read every target on the next successful poll
    needs_resync: bool,
    /// A target write failed since the last poll
    write_failed: bool,
    consecutive_errors: u32,
}

impl SyncState {
    fn new() -> Self {
        Self {
            transitions: HashMap::new(),
            known: HashMap::new(),
            applied: None,
            last_poll: None,
            needs_resync: true,
            write_failed: false,
            consecutive_errors: 0,
        }
    }

    fn request_resync(&mut self) {
        self.needs_resync = true;
        self.last_poll = None;
    }

    /// Drop in-flight transitions; targets may change while paused, so
    /// resync when sync continues.
    fn pause(&mut self) {
        self.transitions.clear();
        self.request_resync();
    }

    /// Run one loop iteration. Returns the source brightness when polled.
    fn tick(&mut self, displays: &mut impl Displays, cfg: &Config, now: Instant) -> Option<u8> {
        let unchanged = self.applied.as_ref().is_some_and(|(source, targets)| {
            *source == cfg.source_monitor && *targets == cfg.targets
        });
        if !unchanged {
            self.transitions.clear();
            self.applied = Some((cfg.source_monitor.clone(), cfg.targets.clone()));
            self.last_poll = None;
        }

        let due = self.last_poll.map_or(true, |t| {
            now.saturating_duration_since(t) >= poll_interval(cfg)
        });
        let polled = if due {
            self.last_poll = Some(now);
            self.poll(displays, cfg, now)
        } else {
            None
        };

        self.advance(displays, now);
        polled
    }

    /// Read the source and plan a transition for every target that is not
    /// already at (or heading to) its desired brightness.
    fn poll(&mut self, displays: &mut impl Displays, cfg: &Config, now: Instant) -> Option<u8> {
        let is_target = |id: &String| cfg.targets.iter().any(|t| t.monitor_id == *id);
        self.transitions.retain(|id, _| is_target(id));
        self.known.retain(|id, _| is_target(id));

        let Some(source_id) = cfg.source_monitor.as_deref() else {
            log::trace!("No source monitor configured");
            return None;
        };
        if cfg.targets.is_empty() {
            log::trace!("No target monitors configured");
            return None;
        }

        let source = match displays.read(source_id) {
            Ok(b) => b,
            Err(e) => {
                log::warn!("Failed to read source brightness: {}", e);
                self.record_failure(displays);
                return None;
            }
        };

        if self.needs_resync {
            self.needs_resync = false;
            self.transitions.clear();
            self.known.clear();
        }

        let mut failed = std::mem::take(&mut self.write_failed);
        for target in &cfg.targets {
            let id = &target.monitor_id;
            let desired = calculate_target_brightness(source, target.offset, target.scale);
            if self.transitions.get(id).is_some_and(|tr| tr.end == desired) {
                continue;
            }

            let current = match self.known.get(id) {
                Some(&value) => value,
                None => match displays.read(id) {
                    Ok(value) => {
                        self.known.insert(id.clone(), value);
                        value
                    }
                    Err(e) => {
                        log::warn!("Failed to read brightness from {}: {}", id, e);
                        self.transitions.remove(id);
                        failed = true;
                        continue;
                    }
                },
            };

            if current == desired {
                self.transitions.remove(id);
                continue;
            }

            log::info!(
                "Transitioning {} from {} to {} over {:.1}s (source: {}, offset: {}, scale: {:.1})",
                id,
                current,
                desired,
                TRANSITION_DURATION.as_secs_f32(),
                source,
                target.offset,
                target.scale
            );
            self.transitions.insert(
                id.clone(),
                TargetTransition {
                    start: current as f32,
                    end: desired,
                    started: now,
                },
            );
        }

        if failed {
            self.record_failure(displays);
        } else {
            self.consecutive_errors = 0;
        }
        Some(source)
    }

    /// Step every active transition. A failed write drops only that target;
    /// the next poll re-reads and retries it.
    fn advance(&mut self, displays: &mut impl Displays, now: Instant) {
        let known = &mut self.known;
        let mut write_failed = false;
        self.transitions.retain(|id, tr| {
            let (value, done) = tr.value_at(now);
            if known.get(id) == Some(&value) {
                return !done;
            }
            match displays.write(id, value) {
                Ok(()) => {
                    log::trace!("{} brightness = {}", id, value);
                    known.insert(id.clone(), value);
                    !done
                }
                Err(e) => {
                    log::warn!("Failed to set brightness on {}: {}", id, e);
                    known.remove(id);
                    write_failed = true;
                    false
                }
            }
        });
        self.write_failed |= write_failed;
    }

    fn record_failure(&mut self, displays: &mut impl Displays) {
        self.consecutive_errors += 1;
        if self.consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
            log::info!("Refreshing monitor list due to errors");
            displays.rescan();
            self.known.clear();
            self.consecutive_errors = 0;
        }
    }

    fn sleep_duration(&self, cfg: &Config, paused: bool, now: Instant) -> Duration {
        if paused {
            return IDLE_TICK;
        }
        if !self.transitions.is_empty() {
            return TRANSITION_TICK;
        }
        let until_poll = self.last_poll.map_or(Duration::ZERO, |t| {
            poll_interval(cfg).saturating_sub(now.saturating_duration_since(t))
        });
        until_poll.clamp(MIN_SLEEP, IDLE_TICK)
    }
}

/// Main synchronization loop (runs in background thread)
///
/// Polls the source on the configured interval, or right away after a
/// settings change, resume or forced sync. Each target transitions on its
/// own, so a failing target is retried on later polls without restarting
/// healthy ones.
fn sync_loop(
    config: Arc<RwLock<Config>>,
    running: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    resync: Arc<AtomicBool>,
    last_brightness: Arc<AtomicU8>,
) {
    let mut ddc = match DdcManager::new() {
        Ok(d) => d,
        Err(e) => {
            log::error!("Failed to initialize DDC manager: {}", e);
            return;
        }
    };

    let mut state = SyncState::new();

    while running.load(Ordering::SeqCst) {
        let cfg = config.read().clone();
        let is_paused = paused.load(Ordering::SeqCst);

        if is_paused {
            state.pause();
        } else {
            if resync.swap(false, Ordering::SeqCst) {
                state.request_resync();
            }
            if let Some(source) = state.tick(&mut ddc, &cfg, Instant::now()) {
                last_brightness.store(source, Ordering::SeqCst);
            }
        }

        thread::sleep(state.sleep_duration(&cfg, is_paused, Instant::now()));
    }

    log::debug!("Sync loop exited");
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;
    use std::collections::HashSet;

    #[derive(Default)]
    struct FakeDisplays {
        values: HashMap<String, u8>,
        unreadable: HashSet<String>,
        unwritable: HashSet<String>,
        writes: Vec<(String, u8)>,
        rescans: u32,
    }

    impl FakeDisplays {
        fn new(values: &[(&str, u8)]) -> Self {
            Self {
                values: values.iter().map(|(id, v)| (id.to_string(), *v)).collect(),
                ..Self::default()
            }
        }

        fn value(&self, id: &str) -> u8 {
            self.values[id]
        }

        fn writes_to(&self, id: &str) -> usize {
            self.writes.iter().filter(|(w, _)| w == id).count()
        }
    }

    impl Displays for FakeDisplays {
        fn read(&mut self, id: &str) -> Result<u8> {
            if self.unreadable.contains(id) {
                bail!("{} disconnected", id);
            }
            self.values.get(id).copied().context("unknown monitor")
        }

        fn write(&mut self, id: &str, value: u8) -> Result<()> {
            if self.unreadable.contains(id) || self.unwritable.contains(id) {
                bail!("{} write failed", id);
            }
            self.values.insert(id.to_string(), value);
            self.writes.push((id.to_string(), value));
            Ok(())
        }

        fn rescan(&mut self) {
            self.rescans += 1;
        }
    }

    fn config(targets: &[(&str, i8)]) -> Config {
        Config {
            source_monitor: Some("src".to_string()),
            targets: targets
                .iter()
                .map(|(id, offset)| TargetConfig {
                    monitor_id: id.to_string(),
                    offset: *offset,
                    scale: 1.0,
                })
                .collect(),
            poll_interval_secs: 10,
            ..Config::default()
        }
    }

    fn secs(s: f32) -> Duration {
        Duration::from_secs_f32(s)
    }

    #[test]
    fn transition_ends_exactly_on_target() {
        let mut fake = FakeDisplays::new(&[("src", 80), ("a", 20)]);
        let cfg = config(&[("a", 0)]);
        let mut state = SyncState::new();
        let t0 = Instant::now();

        assert_eq!(state.tick(&mut fake, &cfg, t0), Some(80));
        state.tick(&mut fake, &cfg, t0 + secs(1.0));
        let mid = fake.value("a");
        assert!(mid > 20 && mid < 80, "intermediate value {}", mid);

        state.tick(&mut fake, &cfg, t0 + secs(5.0));
        assert_eq!(fake.value("a"), 80);
        assert!(state.transitions.is_empty());
    }

    #[test]
    fn never_sleeps_zero_when_poll_overdue() {
        let mut fake = FakeDisplays::new(&[("src", 50), ("a", 50)]);
        let cfg = config(&[("a", 0)]);
        let mut state = SyncState::new();
        let t0 = Instant::now();
        state.tick(&mut fake, &cfg, t0);

        state.pause();
        let late = t0 + secs(60.0);
        assert_eq!(state.sleep_duration(&cfg, true, late), IDLE_TICK);
        assert!(state.sleep_duration(&cfg, false, late) >= MIN_SLEEP);
    }

    #[test]
    fn resume_resyncs_with_unchanged_source() {
        let mut fake = FakeDisplays::new(&[("src", 50), ("a", 50)]);
        let cfg = config(&[("a", 0)]);
        let mut state = SyncState::new();
        let t0 = Instant::now();
        state.tick(&mut fake, &cfg, t0);
        assert!(fake.writes.is_empty());

        state.pause();
        fake.values.insert("a".to_string(), 10);

        let t1 = t0 + secs(1.0);
        assert_eq!(state.tick(&mut fake, &cfg, t1), Some(50));
        state.tick(&mut fake, &cfg, t1 + secs(4.0));
        assert_eq!(fake.value("a"), 50);
    }

    #[test]
    fn settings_change_retargets_active_transition() {
        let mut fake = FakeDisplays::new(&[("src", 80), ("a", 20)]);
        let mut cfg = config(&[("a", 0)]);
        let mut state = SyncState::new();
        let t0 = Instant::now();
        state.tick(&mut fake, &cfg, t0);
        state.tick(&mut fake, &cfg, t0 + secs(1.0));

        cfg.targets[0].offset = -30;
        state.tick(&mut fake, &cfg, t0 + secs(1.2));
        assert_eq!(state.transitions["a"].end, 50);

        state.tick(&mut fake, &cfg, t0 + secs(5.0));
        assert_eq!(fake.value("a"), 50);
    }

    #[test]
    fn removed_target_stops_transitioning() {
        let mut fake = FakeDisplays::new(&[("src", 80), ("a", 20), ("b", 20)]);
        let mut cfg = config(&[("a", 0), ("b", 0)]);
        let mut state = SyncState::new();
        let t0 = Instant::now();
        state.tick(&mut fake, &cfg, t0);
        state.tick(&mut fake, &cfg, t0 + secs(1.0));
        let b_before = fake.value("b");

        cfg.targets.retain(|t| t.monitor_id == "a");
        state.tick(&mut fake, &cfg, t0 + secs(1.2));
        state.tick(&mut fake, &cfg, t0 + secs(5.0));
        assert_eq!(fake.value("a"), 80);
        assert_eq!(fake.value("b"), b_before);
    }

    #[test]
    fn failed_target_retried_without_restarting_healthy_one() {
        let mut fake = FakeDisplays::new(&[("src", 80), ("a", 20), ("b", 20)]);
        fake.unreadable.insert("b".to_string());
        let cfg = config(&[("a", 0), ("b", 0)]);
        let mut state = SyncState::new();
        let t0 = Instant::now();

        state.tick(&mut fake, &cfg, t0);
        state.tick(&mut fake, &cfg, t0 + secs(5.0));
        assert_eq!(fake.value("a"), 80);
        let a_writes = fake.writes_to("a");

        fake.unreadable.clear();
        let t1 = t0 + secs(10.0);
        state.tick(&mut fake, &cfg, t1);
        state.tick(&mut fake, &cfg, t1 + secs(4.0));
        assert_eq!(fake.value("b"), 80);
        assert_eq!(fake.writes_to("a"), a_writes);
    }

    #[test]
    fn failed_write_is_retried_on_next_poll() {
        let mut fake = FakeDisplays::new(&[("src", 80), ("a", 20)]);
        fake.unwritable.insert("a".to_string());
        let cfg = config(&[("a", 0)]);
        let mut state = SyncState::new();
        let t0 = Instant::now();

        state.tick(&mut fake, &cfg, t0);
        state.tick(&mut fake, &cfg, t0 + secs(1.0));
        assert!(state.transitions.is_empty());

        fake.unwritable.clear();
        let t1 = t0 + secs(10.0);
        state.tick(&mut fake, &cfg, t1);
        state.tick(&mut fake, &cfg, t1 + secs(4.0));
        assert_eq!(fake.value("a"), 80);
    }

    #[test]
    fn repeated_failures_rescan_monitors() {
        let mut fake = FakeDisplays::new(&[("src", 80), ("a", 20)]);
        fake.unreadable.insert("a".to_string());
        let cfg = config(&[("a", 0)]);
        let mut state = SyncState::new();
        let t0 = Instant::now();

        for i in 0..MAX_CONSECUTIVE_ERRORS {
            state.tick(&mut fake, &cfg, t0 + secs(10.0 * i as f32));
        }
        assert_eq!(fake.rescans, 1);
    }
}
