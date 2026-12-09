use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::anyhow;
use etiage_coeur::{
    Action, Element, Engine, Event, GIB, Inventory, Kind, Level, Requester, Sample, State,
    classify, decide, format_duration, item_name,
};
use etiage_sondes::{
    Clock, Context, DiskProbe, Found, History, Notifier, ProcessProbe, facts, full_scan, measure,
    services,
};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;

use super::config::Config;
use super::protocol;

/// The daemon's probes, behind their traits.
pub struct Probes {
    pub disk: Arc<dyn DiskProbe>,
    pub processes: Arc<dyn ProcessProbe>,
    pub clock: Arc<dyn Clock>,
    pub notifier: Arc<dyn Notifier>,
}

/// Persistent index: directories found by the last full scan.
/// The on-disk key stays `trouves`.
#[derive(Serialize, Deserialize, Default)]
struct Index {
    #[serde(rename = "trouves")]
    found: Vec<Found>,
}

struct Inner {
    config: Config,
    probes: Probes,
    directory: PathBuf,
    history: History,
    engine: Mutex<Engine>,
    inventory: Mutex<Inventory>,
    index: Mutex<Vec<Found>>,
    in_progress: AtomicBool,
    cancel: AtomicBool,
    /// Action of the inventory thread in progress, so only a full scan is
    /// cancelled when a wave starts. A refresh continues.
    action_in_progress: Mutex<Option<Action>>,
    services: Vec<etiage_sondes::Service>,
    last_auto_s: Mutex<u64>,
    events: tokio::sync::broadcast::Sender<Event>,
}

/// The daemon: one measurement tick every `period_s`, and a command server
/// on `127.0.0.1:port_cli`. The MCP server sits on top of it.
pub struct Daemon {
    inner: Arc<Inner>,
}

impl Daemon {
    pub fn new(config: Config, probes: Probes, directory: PathBuf) -> Self {
        let history = History::new(directory.clone());
        let now = probes.clock.now();
        // At startup: reread recent history, prime the engine, purge.
        let past = history.read_since(now.saturating_sub(config.thresholds.long_window_s));
        let mut engine = Engine::new(config.thresholds);
        engine.prime(&past);
        if let Err(e) = history.purge(now) {
            tracing::warn!("history purge: {e}");
        }
        let index = load_index(&directory).unwrap_or_default();
        let services = services(&config.home);
        Self {
            inner: Arc::new(Inner {
                config,
                probes,
                directory,
                history,
                engine: Mutex::new(engine),
                inventory: Mutex::new(Inventory::default()),
                index: Mutex::new(index),
                in_progress: AtomicBool::new(false),
                cancel: AtomicBool::new(false),
                action_in_progress: Mutex::new(None),
                services,
                last_auto_s: Mutex::new(0),
                events: tokio::sync::broadcast::channel(64).0,
            }),
        }
    }

    /// One tick: measure, engine, history, notifications, inventory if due.
    pub async fn tick(&self) -> Vec<Event> {
        let now = self.inner.probes.clock.now();
        let measurement = match self.inner.probes.disk.measure() {
            Ok(measurement) => measurement,
            Err(e) => {
                // A failed measurement is logged; the tick is skipped.
                tracing::warn!("disk measurement failed: {e}");
                return Vec::new();
            }
        };
        let rustc = self.inner.probes.processes.rustc();
        let sample = Sample {
            instant: now,
            free: measurement.free,
            total: measurement.total,
            rustc,
        };
        if let Err(err) = self.inner.history.append(&sample) {
            tracing::warn!("history write: {err}");
        }
        let events = self.inner.engine.lock().unwrap().advance(sample);
        // A full scan already running must not keep walking the disk once
        // compilation has started. One sample above the threshold is enough:
        // waiting for the established wave would miss the first tick.
        if rustc > self.inner.config.thresholds.wave_threshold
            || self.state().is_some_and(|state| state.in_wave)
        {
            let action = self.inner.action_in_progress.lock().unwrap();
            if *action == Some(Action::FullScan) {
                self.inner.cancel.store(true, Ordering::SeqCst);
            }
        }
        for event in &events {
            // best effort: a subscriber must not fail a tick
            let _ = self.inner.events.send(event.clone());
        }
        for event in &events {
            match event {
                Event::Rise { to, .. } => self.notify_for(*to),
                Event::Reminder { level } => self.notify_for(*level),
                Event::Fall { .. } => {}
            }
        }
        // Automatic inventory on every rise.
        if events
            .iter()
            .any(|event| matches!(event, Event::Rise { .. }))
        {
            self.request_inventory(Requester::Automatic).await;
        }
        // Then every 3 600 s while the level is at least Attention.
        let level = self.state().map(|state| state.level);
        let trigger = {
            let mut last = self.inner.last_auto_s.lock().unwrap();
            if level.is_some_and(|level| level >= Level::Attention)
                && now.saturating_sub(*last) >= 3_600
            {
                *last = now;
                true
            } else {
                false
            }
        };
        if trigger {
            self.request_inventory(Requester::Automatic).await;
        }
        events
    }

    pub fn state(&self) -> Option<State> {
        self.inner.engine.lock().unwrap().state()
    }

    pub fn inventory(&self) -> Inventory {
        self.inner.inventory.lock().unwrap().clone()
    }

    /// Installs an inventory (for tests).
    pub fn set_inventory(&self, inventory: Inventory) {
        *self.inner.inventory.lock().unwrap() = inventory;
    }

    /// Decides and, unless the action is `Nothing`, runs the inventory on
    /// a separate thread. One inventory at a time: a request while another
    /// is running returns `Nothing`.
    pub async fn request_inventory(&self, requester: Requester) -> Action {
        let now = self.inner.probes.clock.now();
        let (full_age, measure_age, in_wave) = {
            let inventory = self.inner.inventory.lock().unwrap();
            let state = self.inner.engine.lock().unwrap().state();
            let rustc = self.inner.probes.processes.rustc();
            // The engine only establishes a wave on the second sample.
            // At startup rustc is already high: a full scan is still refused.
            let immediate_wave = rustc > self.inner.config.thresholds.wave_threshold;
            (
                inventory
                    .completed_at
                    .map(|completed| now.saturating_sub(completed)),
                Some(now.saturating_sub(inventory.taken_at)),
                state.is_some_and(|state| state.in_wave) || immediate_wave,
            )
        };
        let action = decide(requester, in_wave, full_age, measure_age);
        if action == Action::Nothing {
            return action;
        }
        if self.inner.in_progress.swap(true, Ordering::SeqCst) {
            return Action::Nothing;
        }
        // Under the same lock as the tick that cancels: otherwise a tick can
        // reapply the previous inventory's cancellation onto the new one.
        {
            let mut action_in_progress = self.inner.action_in_progress.lock().unwrap();
            self.inner.cancel.store(false, Ordering::SeqCst);
            *action_in_progress = Some(action);
        }
        let inner = self.inner.clone();
        std::thread::spawn(move || run_inventory(inner, action, now));
        action
    }

    pub fn history(&self, since: u64) -> Vec<Sample> {
        self.inner.history.read_since(since)
    }

    pub fn acknowledge(&self, for_s: u64) {
        let until = self.inner.probes.clock.now() + for_s;
        self.inner.engine.lock().unwrap().acknowledge(until);
    }

    pub fn acknowledged_until(&self) -> Option<u64> {
        self.inner.engine.lock().unwrap().acknowledged_until()
    }

    /// Current daemon time (for ages).
    pub fn now(&self) -> u64 {
        self.inner.probes.clock.now()
    }

    /// Channel of level events (rises, falls, reminders).
    pub fn subscribe_events(&self) -> tokio::sync::broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }

    /// Loop: one tick every `period_s`, and the command port.
    pub async fn serve(self: Arc<Self>) -> anyhow::Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", self.inner.config.port_cli))
            .await
            .map_err(|_| {
                anyhow!(
                    "etiage: a daemon is already listening on port {}",
                    self.inner.config.port_cli
                )
            })?;
        tracing::info!(
            "etiage listening on 127.0.0.1:{}",
            self.inner.config.port_cli
        );
        // The MCP server runs beside it, on its own port.
        let port_mcp = self.inner.config.port_mcp;
        let daemon = self.clone();
        tokio::spawn(async move {
            if let Err(e) = crate::mcp::serve_mcp(daemon, port_mcp).await {
                tracing::warn!("MCP server: {e}");
            }
        });
        // Initial inventory.
        let daemon = self.clone();
        tokio::spawn(async move {
            daemon.request_inventory(Requester::Automatic).await;
        });
        let period = Duration::from_secs(self.inner.config.period_s);
        let mut ticker = tokio::time::interval(period);
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    self.tick().await;
                }
                accepted = listener.accept() => match accepted {
                    Ok((stream, _)) => {
                        let daemon = self.clone();
                        tokio::spawn(async move {
                            protocol::handle_connection(daemon, stream).await;
                        });
                    }
                    Err(e) => tracing::warn!("accept: {e}"),
                },
            }
        }
    }

    /// macOS notification for a rise or a reminder.
    fn notify_for(&self, level: Level) {
        let state = self.state();
        let (free, remaining) = state
            .as_ref()
            .map(|state| (state.free, state.remaining_s))
            .unwrap_or((0, None));
        let mut body = format!("{} GiB free", free / GIB);
        if let Some(remaining) = remaining {
            body += &format!(", about {} left", format_duration(remaining));
        }
        body += ".";
        let inventory = self.inner.inventory.lock().unwrap();
        if let Some(top) = inventory.elements.first() {
            body += &format!(
                " Largest item: {} ({} GiB).",
                item_name(&top.path),
                top.bytes / GIB
            );
        }
        drop(inventory);
        self.inner
            .probes
            .notifier
            .notify(&format!("Disk: {}", level.name()), &body);
    }
}

fn load_index(directory: &Path) -> Option<Vec<Found>> {
    let contents = std::fs::read_to_string(directory.join("inventaire.json")).ok()?;
    serde_json::from_str::<Index>(&contents)
        .ok()
        .map(|index| index.found)
}

fn save_index(directory: &Path, found: &[Found]) {
    let index = Index {
        found: found.to_vec(),
    };
    if let Ok(json) = serde_json::to_string(&index)
        && let Err(e) = std::fs::write(directory.join("inventaire.json"), json)
    {
        tracing::warn!("index save: {e}");
    }
}

/// Runs a full scan or a refresh, at low priority.
fn run_inventory(inner: Arc<Inner>, action: Action, now: u64) {
    // Low priority: the inventory must not worsen the measured load.
    // Tests set the variable: a background thread is not scheduled while
    // the machine is compiling, and the suite then waits forever.
    #[cfg(target_os = "macos")]
    unsafe {
        if std::env::var_os("ETIAGE_TEST_FOREGROUND_INVENTORY").is_none() {
            libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_BACKGROUND, 0);
        }
    }
    match action {
        Action::FullScan => {
            let previous_found = inner.index.lock().unwrap().clone();
            let previous_elements = inner.inventory.lock().unwrap().elements.clone();
            let scan = full_scan(&inner.config.roots, &inner.config.home, &inner.cancel);
            let mut partial = scan.partial;
            // An unread root (missing, or a cancelled scan) must not forget
            // what was already found there. Those paths are not measured:
            // a missing path would look like a deletion.
            let mut unmeasured = Vec::new();
            for previous in previous_found {
                if scan.found.iter().any(|found| found.path == previous.path) {
                    continue;
                }
                let unreadable = root_unread(&inner.config.roots, &previous.path);
                if partial && (unreadable || inner.cancel.load(Ordering::Relaxed)) {
                    unmeasured.push(previous);
                }
            }
            let (mut elements, interrupted) =
                measure_found(&inner, &scan.found, &previous_elements);
            if interrupted {
                partial = true;
            }
            if !unmeasured.is_empty() {
                {
                    let mut index = inner.index.lock().unwrap();
                    for found in &unmeasured {
                        if !index.iter().any(|kept| kept.path == found.path) {
                            index.push(found.clone());
                        }
                    }
                    save_index(&inner.directory, &index);
                }
                for found in &unmeasured {
                    let path = found.path.to_string_lossy();
                    if elements.iter().any(|element| element.path == path) {
                        continue;
                    }
                    if let Some(previous) = previous_elements
                        .iter()
                        .find(|element| element.path == path)
                    {
                        elements.push(previous.clone());
                    }
                }
                elements.sort_by_key(|element| std::cmp::Reverse(element.bytes));
            }
            let mut inventory = inner.inventory.lock().unwrap();
            inventory.elements = elements;
            inventory.taken_at = now;
            inventory.partial = partial;
            if !partial {
                inventory.completed_at = Some(now);
            }
        }
        Action::Refresh => {
            let found = inner.index.lock().unwrap().clone();
            let previous_elements = inner.inventory.lock().unwrap().elements.clone();
            let (elements, interrupted) = measure_found(&inner, &found, &previous_elements);
            let mut inventory = inner.inventory.lock().unwrap();
            inventory.elements = elements;
            inventory.taken_at = now;
            // A later successful refresh must not clear `partial`.
            if interrupted {
                inventory.partial = true;
            }
        }
        Action::Nothing => {}
    }
    *inner.action_in_progress.lock().unwrap() = None;
    inner.in_progress.store(false, Ordering::SeqCst);
}

/// Measures `found`. A stop (cancel or load) keeps the unmeasured tail in
/// the index and republishes the sizes already known: a remeasured prefix
/// does not replace the last served state. A path that is really gone is
/// removed, unless cancellation lands during its measurement.
fn measure_found(inner: &Inner, found: &[Found], previous: &[Element]) -> (Vec<Element>, bool) {
    let ctx = Context {
        builds: inner.probes.processes.compile_directories(),
        services: inner.services.clone(),
    };
    let mut kept = Vec::new();
    let mut elements = Vec::new();
    let mut waited = 0u64;
    let mut interrupted = false;
    for (i, item) in found.iter().enumerate() {
        if inner.cancel.load(Ordering::Relaxed) || !wait_if_loaded(inner, &mut waited) {
            interrupted = true;
            kept.extend(found[i..].iter().cloned());
            break;
        }
        let exclude = exclude_incrementals(found, item);
        match measure(&item.path, &exclude, &inner.cancel) {
            Some((bytes, mtime)) => {
                let facts = facts(item, &ctx);
                let (family, obstacles) = classify(&facts);
                kept.push(item.clone());
                elements.push(Element {
                    path: item.path.to_string_lossy().into_owned(),
                    kind: item.kind,
                    bytes,
                    last_write: mtime,
                    family,
                    obstacles,
                });
            }
            None if inner.cancel.load(Ordering::Relaxed) => {
                interrupted = true;
                kept.extend(found[i..].iter().cloned());
                break;
            }
            None => {}
        }
    }
    if interrupted {
        for item in &kept {
            let path = item.path.to_string_lossy();
            if elements.iter().any(|element| element.path == path) {
                continue;
            }
            if let Some(previous) = previous.iter().find(|element| element.path == path) {
                elements.push(previous.clone());
            }
        }
    }
    elements.sort_by_key(|element| std::cmp::Reverse(element.bytes));
    {
        let mut index = inner.index.lock().unwrap();
        *index = kept;
        save_index(&inner.directory, &index);
    }
    (elements, interrupted)
}

/// `true` when `path` is under a root that is not a readable directory.
/// The root could not be walked, so the known entry stays.
fn root_unread(roots: &[PathBuf], path: &Path) -> bool {
    roots.iter().any(|root| {
        path.starts_with(root) && !std::fs::symlink_metadata(root).is_ok_and(|meta| meta.is_dir())
    })
}

/// The `incremental` entries of an item, so they are not counted twice.
fn exclude_incrementals(found: &[Found], item: &Found) -> Vec<PathBuf> {
    found
        .iter()
        .filter(|other| other.kind == Kind::Incremental && other.path.starts_with(&item.path))
        .map(|other| other.path.clone())
        .collect()
}

/// Between two directories, if the load exceeds the threshold, wait
/// `pause_charge_s`. Returns `false` after 10 minutes of accumulated wait
/// (the caller marks `partial`). Each pause counts as 30 s, even when the
/// real sleep is shorter: a test can stop without waiting.
fn wait_if_loaded(inner: &Inner, waited: &mut u64) -> bool {
    while inner.probes.processes.load() > inner.config.charge_max {
        if inner.cancel.load(Ordering::Relaxed) {
            return false;
        }
        // One-second slices: a wave that starts during the pause must be
        // able to cut the scan without waiting for the pause to finish.
        let mut left = inner.config.pause_charge_s;
        while left > 0 {
            if inner.cancel.load(Ordering::Relaxed) {
                return false;
            }
            let step = left.min(1);
            std::thread::sleep(Duration::from_secs(step));
            left -= step;
        }
        *waited += 30;
        if *waited >= 600 {
            return false;
        }
    }
    true
}

impl Daemon {
    /// Command listen port (for tests).
    pub fn cli_port(&self) -> u16 {
        self.inner.config.port_cli
    }
}
