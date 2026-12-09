//! Daemon tests with probe doubles and a clock driven by hand.

use std::collections::VecDeque;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use etiage_coeur::{Action, Element, Family, GIB, Inventory, Kind, Level, Requester, Sample};
use etiage_serveur::{Config, Daemon, Probes};
use etiage_sondes::{Clock, DiskProbe, Measurement, Notifier, ProcessProbe};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn tmp() -> PathBuf {
    // See `run_inventory`: keep the inventory thread schedulable.
    // Set once, before any inventory thread, and never cleared.
    unsafe { std::env::set_var("ETIAGE_TEST_FOREGROUND_INVENTORY", "1") };
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!("etiage-demon-{}-{}", std::process::id(), n))
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct FakeDisk {
    current: Mutex<Measurement>,
    errors: Mutex<VecDeque<io::Error>>,
}
impl DiskProbe for FakeDisk {
    fn measure(&self) -> io::Result<Measurement> {
        if let Some(e) = self.errors.lock().unwrap().pop_front() {
            return Err(e);
        }
        Ok(*self.current.lock().unwrap())
    }
}

struct FakeProcesses {
    rustc: u32,
    charge: f64,
}
impl ProcessProbe for FakeProcesses {
    fn rustc(&self) -> u32 {
        self.rustc
    }
    fn compile_directories(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    fn load(&self) -> f64 {
        self.charge
    }
}

struct FakeClock {
    t: Mutex<u64>,
}
impl Clock for FakeClock {
    fn now(&self) -> u64 {
        *self.t.lock().unwrap()
    }
}

#[derive(Default)]
struct FakeNotifier {
    sent: Mutex<Vec<(String, String)>>,
}
impl Notifier for FakeNotifier {
    fn notify(&self, title: &str, body: &str) {
        self.sent
            .lock()
            .unwrap()
            .push((title.to_string(), body.to_string()));
    }
}

struct Bench {
    daemon: Arc<Daemon>,
    disk: Arc<FakeDisk>,
    clock: Arc<FakeClock>,
    notifications: Arc<FakeNotifier>,
    directory: PathBuf,
    roots: PathBuf,
}

fn bench(free_gib: u64, rustc: u32, charge: f64, charge_max: f64) -> Bench {
    let directory = tmp();
    let roots = directory.join("racines");
    std::fs::create_dir_all(&roots).unwrap();
    let config = Config {
        roots: vec![roots.clone()],
        home: directory.clone(),
        volume: PathBuf::from("/System/Volumes/Data"),
        port_cli: free_port(),
        port_mcp: free_port(),
        charge_max,
        ..Default::default()
    };
    let disk = Arc::new(FakeDisk {
        current: Mutex::new(Measurement {
            free: free_gib * GIB,
            total: 1_862 * GIB,
        }),
        errors: Mutex::new(VecDeque::new()),
    });
    let clock = Arc::new(FakeClock {
        t: Mutex::new(1_800_000_000),
    });
    let notifications = Arc::new(FakeNotifier::default());
    let processes = Arc::new(FakeProcesses { rustc, charge });
    let probes = Probes {
        disk: disk.clone(),
        processes,
        clock: clock.clone(),
        notifier: notifications.clone(),
    };
    let daemon = Arc::new(Daemon::new(config, probes, directory.clone()));
    Bench {
        daemon,
        disk,
        clock,
        notifications,
        directory,
        roots,
    }
}

fn set_free(b: &Bench, gib: u64) {
    *b.disk.current.lock().unwrap() = Measurement {
        free: gib * GIB,
        total: 1_862 * GIB,
    };
}

fn set_time(b: &Bench, t: u64) {
    *b.clock.t.lock().unwrap() = t;
}

#[tokio::test]
async fn a_rise_sends_a_notification() {
    let b = bench(290, 0, 0.0, 60.0);
    let events = b.daemon.tick().await;
    assert!(events.iter().any(|e| matches!(
        e,
        etiage_coeur::Event::Rise {
            to: Level::Attention,
            ..
        }
    )));
    let sent = b.notifications.sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "Disk: attention");
    assert!(sent[0].1.contains("290 GiB free"), "{}", sent[0].1);
    std::fs::remove_dir_all(&b.directory).ok();
}

#[tokio::test]
async fn a_fall_sends_no_notification() {
    let b = bench(290, 0, 0.0, 60.0);
    b.daemon.tick().await; // rise at t0
    for i in 1..=23 {
        set_time(&b, 1_800_000_000 + i * 30);
        set_free(&b, 310);
        b.daemon.tick().await; // fall at t0 + 600 s
    }
    let sent = b.notifications.sent.lock().unwrap();
    assert_eq!(sent.len(), 1, "{sent:?}");
    std::fs::remove_dir_all(&b.directory).ok();
}

#[tokio::test]
async fn each_tick_writes_a_sample() {
    let b = bench(400, 0, 0.0, 60.0);
    for i in 0..3 {
        set_time(&b, 1_800_000_000 + i * 30);
        b.daemon.tick().await;
    }
    let h = etiage_sondes::History::new(b.directory.clone());
    assert_eq!(h.read_since(0).len(), 3);
    std::fs::remove_dir_all(&b.directory).ok();
}

#[tokio::test]
async fn a_measurement_error_does_not_kill_the_daemon() {
    let b = bench(400, 0, 0.0, 60.0);
    b.disk
        .errors
        .lock()
        .unwrap()
        .push_back(io::Error::other("boom"));
    let e1 = b.daemon.tick().await;
    assert!(e1.is_empty());
    assert!(b.daemon.state().is_none());
    set_time(&b, 1_800_000_030);
    b.daemon.tick().await;
    assert!(b.daemon.state().is_some());
    std::fs::remove_dir_all(&b.directory).ok();
}

#[tokio::test]
async fn the_daemon_restores_its_windows_on_restart() {
    let directory = tmp();
    std::fs::create_dir_all(&directory).unwrap();
    let h = etiage_sondes::History::new(directory.clone());
    h.append(&Sample {
        instant: 3_300,
        free: 390 * GIB,
        total: 1_862 * GIB,
        rustc: 0,
    })
    .unwrap();
    h.append(&Sample {
        instant: 3_360,
        free: 385 * GIB,
        total: 1_862 * GIB,
        rustc: 0,
    })
    .unwrap();

    let config = Config {
        roots: vec![directory.join("racines")],
        home: directory.clone(),
        port_cli: free_port(),
        port_mcp: free_port(),
        ..Default::default()
    };
    let disk = Arc::new(FakeDisk {
        current: Mutex::new(Measurement {
            free: 380 * GIB,
            total: 1_862 * GIB,
        }),
        errors: Mutex::new(VecDeque::new()),
    });
    let clock = Arc::new(FakeClock {
        t: Mutex::new(3_600),
    });
    let probes = Probes {
        disk,
        processes: Arc::new(FakeProcesses {
            rustc: 0,
            charge: 0.0,
        }),
        clock: clock.clone(),
        notifier: Arc::new(FakeNotifier::default()),
    };
    let daemon = Arc::new(Daemon::new(config, probes, directory.clone()));
    daemon.tick().await;
    let state = daemon.state().unwrap();
    assert!(
        state.short_rate.is_some(),
        "short rate expected after priming: {state:?}"
    );
    std::fs::remove_dir_all(&directory).ok();
}

#[tokio::test]
async fn the_state_protocol_replies_in_json() {
    let b = bench(400, 0, 0.0, 60.0);
    let port = b.daemon.cli_port();
    let handle = tokio::spawn(b.daemon.clone().serve());
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream
        .write_all(b"{\"command\":\"state\"}\n")
        .await
        .unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let rep: serde_json::Value = serde_json::from_slice(&buf).unwrap();
    assert!(rep.get("state").is_some());
    assert_eq!(rep["state"]["niveau"], "ok");
    assert!(rep.get("top_items").is_some());
    handle.abort();
    std::fs::remove_dir_all(&b.directory).ok();
}

#[tokio::test]
async fn state_replies_in_under_50_ms_during_an_inventory() {
    // Load above the threshold: the inventory waits 30 s before measuring.
    let b = bench(400, 0, 999.0, 0.0);
    let p = b.roots.join("p");
    std::fs::create_dir_all(p.join("target/release")).unwrap();
    std::fs::write(p.join("Cargo.toml"), "").unwrap();
    std::fs::write(p.join("target/release/x"), vec![0u8; 1024]).unwrap();
    let port = b.daemon.cli_port();
    let handle = tokio::spawn(b.daemon.clone().serve());
    // The initial inventory is running and blocked on load (999 > 0): it waits.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let start = Instant::now();
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream
        .write_all(b"{\"command\":\"state\"}\n")
        .await
        .unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_millis(50),
        "state took {elapsed:?}"
    );
    handle.abort();
    std::fs::remove_dir_all(&b.directory).ok();
}

#[tokio::test]
async fn a_second_daemon_refuses_to_start() {
    let b = bench(400, 0, 0.0, 60.0);
    let port = b.daemon.cli_port();
    let handle = tokio::spawn(b.daemon.clone().serve());
    tokio::time::sleep(Duration::from_millis(200)).await;
    let config = Config {
        roots: vec![b.roots.clone()],
        home: b.directory.clone(),
        port_cli: port,
        port_mcp: free_port(),
        ..Default::default()
    };
    let probes = Probes {
        disk: Arc::new(FakeDisk {
            current: Mutex::new(Measurement {
                free: 400 * GIB,
                total: 1_862 * GIB,
            }),
            errors: Mutex::new(VecDeque::new()),
        }),
        processes: Arc::new(FakeProcesses {
            rustc: 0,
            charge: 0.0,
        }),
        clock: Arc::new(FakeClock {
            t: Mutex::new(1_800_000_000),
        }),
        notifier: Arc::new(FakeNotifier::default()),
    };
    let demon2 = Arc::new(Daemon::new(config, probes, tmp()));
    let r = demon2.serve().await;
    assert!(r.is_err());
    assert!(r.unwrap_err().to_string().contains("already listening"));
    handle.abort();
    std::fs::remove_dir_all(&b.directory).ok();
}

#[tokio::test]
async fn the_notification_names_the_largest_item() {
    let b = bench(290, 0, 0.0, 60.0);
    let now = *b.clock.t.lock().unwrap();
    b.daemon.set_inventory(Inventory {
        taken_at: now,
        completed_at: Some(now),
        partial: false,
        elements: vec![Element {
            path: "/x/api/integration".into(),
            kind: Kind::Target,
            bytes: 101 * GIB,
            last_write: 0,
            family: Family::NoKnownObstacle,
            obstacles: vec![],
        }],
    });
    b.daemon.tick().await;
    let sent = b.notifications.sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0].1.contains("api/integration (101 GiB)"),
        "{}",
        sent[0].1
    );
    std::fs::remove_dir_all(&b.directory).ok();
}

#[tokio::test]
async fn no_full_scan_during_a_wave() {
    let b = bench(290, 30, 0.0, 60.0);
    b.daemon.tick().await; // t0: rise, wave not established yet
    set_time(&b, 1_800_000_030);
    b.daemon.tick().await; // t0+30: wave established (30 rustc twice)
    assert!(b.daemon.state().unwrap().in_wave);
    let action = b.daemon.request_inventory(Requester::Automatic).await;
    assert_ne!(action, Action::FullScan, "no full scan during a wave");
    std::fs::remove_dir_all(&b.directory).ok();
}

/// rustc is already above the threshold at startup: the engine does not
/// yet have two samples, but a full scan would still walk the disk
/// during the build.
#[tokio::test]
async fn rustc_already_high_does_not_start_a_full_scan() {
    let b = bench(400, 30, 0.0, 60.0);
    let action = b.daemon.request_inventory(Requester::Automatic).await;
    assert_ne!(
        action,
        Action::FullScan,
        "rustc already above the threshold: no full scan"
    );
    std::fs::remove_dir_all(&b.directory).ok();
}

fn write_index(directory: &std::path::Path, paths: &[std::path::PathBuf]) {
    let found: Vec<serde_json::Value> = paths
        .iter()
        .map(|c| {
            serde_json::json!({
                "chemin": c.to_string_lossy(),
                "genre": "Target",
                "projet": null,
            })
        })
        .collect();
    std::fs::write(
        directory.join("inventaire.json"),
        serde_json::json!({ "trouves": found }).to_string(),
    )
    .unwrap();
}

async fn wait_for_inventory(daemon: &Daemon, taken_before: u64) {
    let start = Instant::now();
    loop {
        if daemon.inventory().taken_at != taken_before {
            return;
        }
        if start.elapsed() > Duration::from_secs(3) {
            panic!("the inventory did not finish");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A missing root makes the scan partial: items already known under
/// that root stay served.
#[tokio::test]
async fn a_partial_scan_keeps_items_under_a_missing_root() {
    let directory = tmp();
    let root_ok = directory.join("ok");
    let missing_root = directory.join("absent");
    std::fs::create_dir_all(&root_ok).unwrap();
    let known = missing_root.join("proj/target");
    write_index(&directory, std::slice::from_ref(&known));
    let config = Config {
        roots: vec![root_ok, missing_root],
        home: directory.clone(),
        volume: PathBuf::from("/System/Volumes/Data"),
        port_cli: free_port(),
        port_mcp: free_port(),
        charge_max: 60.0,
        ..Default::default()
    };
    let daemon = Daemon::new(
        config,
        Probes {
            disk: Arc::new(FakeDisk {
                current: Mutex::new(Measurement {
                    free: 400 * GIB,
                    total: 1_862 * GIB,
                }),
                errors: Mutex::new(VecDeque::new()),
            }),
            processes: Arc::new(FakeProcesses {
                rustc: 0,
                charge: 0.0,
            }),
            clock: Arc::new(FakeClock {
                t: Mutex::new(1_800_000_000),
            }),
            notifier: Arc::new(FakeNotifier::default()),
        },
        directory.clone(),
    );
    daemon.set_inventory(Inventory {
        taken_at: 0,
        completed_at: None,
        partial: false,
        elements: vec![Element {
            path: known.to_string_lossy().into_owned(),
            kind: Kind::Target,
            bytes: 5 * GIB,
            last_write: 0,
            family: Family::NoKnownObstacle,
            obstacles: vec![],
        }],
    });
    let action = daemon.request_inventory(Requester::Automatic).await;
    assert_eq!(action, Action::FullScan);
    wait_for_inventory(&daemon, 0).await;
    let inv = daemon.inventory();
    assert!(inv.partial, "missing root: partial scan");
    assert!(inv.completed_at.is_none());
    assert!(
        inv.elements
            .iter()
            .any(|e| e.path == known.to_string_lossy()),
        "the item under the unread root must stay, got: {inv:?}"
    );
    std::fs::remove_dir_all(&directory).ok();
}

/// Load stops the measurement before the end: the known index must not
/// be replaced by the remeasured prefix.
#[tokio::test]
async fn a_load_interruption_keeps_the_index() {
    let directory = tmp();
    let roots = directory.join("racines");
    std::fs::create_dir_all(&roots).unwrap();
    let a = directory.join("a");
    let b = directory.join("b");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(a.join("f"), "a").unwrap();
    std::fs::write(b.join("f"), "b").unwrap();
    write_index(&directory, &[a.clone(), b.clone()]);
    let now = 1_800_000_000u64;
    let config = Config {
        roots: vec![roots],
        home: directory.clone(),
        volume: PathBuf::from("/System/Volumes/Data"),
        port_cli: free_port(),
        port_mcp: free_port(),
        charge_max: 60.0,
        // 0: the stop is immediate, the test does not wait ten minutes.
        pause_charge_s: 0,
        ..Default::default()
    };
    let daemon = Daemon::new(
        config,
        Probes {
            disk: Arc::new(FakeDisk {
                current: Mutex::new(Measurement {
                    free: 400 * GIB,
                    total: 1_862 * GIB,
                }),
                errors: Mutex::new(VecDeque::new()),
            }),
            processes: Arc::new(FakeProcesses {
                rustc: 0,
                charge: 100.0,
            }),
            clock: Arc::new(FakeClock { t: Mutex::new(now) }),
            notifier: Arc::new(FakeNotifier::default()),
        },
        directory.clone(),
    );
    let taken_before = now - 1_000;
    daemon.set_inventory(Inventory {
        taken_at: taken_before,
        completed_at: Some(now),
        partial: false,
        elements: vec![
            Element {
                path: a.to_string_lossy().into_owned(),
                kind: Kind::Target,
                bytes: 4 * GIB,
                last_write: 1,
                family: Family::NoKnownObstacle,
                obstacles: vec![],
            },
            Element {
                path: b.to_string_lossy().into_owned(),
                kind: Kind::Target,
                bytes: 2 * GIB,
                last_write: 1,
                family: Family::NoKnownObstacle,
                obstacles: vec![],
            },
        ],
    });
    let action = daemon.request_inventory(Requester::Automatic).await;
    assert_eq!(action, Action::Refresh);
    wait_for_inventory(&daemon, taken_before).await;
    let inv = daemon.inventory();
    assert!(inv.partial);
    let mut paths: Vec<&str> = inv.elements.iter().map(|e| e.path.as_str()).collect();
    paths.sort();
    let mut expected = vec![
        a.to_string_lossy().into_owned(),
        b.to_string_lossy().into_owned(),
    ];
    expected.sort();
    assert_eq!(paths, expected, "both known items stay served");
    std::fs::remove_dir_all(&directory).ok();
}

/// A full scan already measuring is cut as soon as rustc rises above
/// the threshold. Sizes already known stay served.
#[tokio::test]
async fn a_wave_cancels_the_scan_already_running() {
    let directory = tmp();
    let roots = directory.join("racines");
    let project = roots.join("proj");
    let target = project.join("target");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(project.join("Cargo.toml"), "[package]\nname=\"p\"\n").unwrap();
    std::fs::write(target.join("f"), "x").unwrap();
    write_index(&directory, std::slice::from_ref(&target));
    let now = 1_800_000_000u64;
    let rustc = Arc::new(AtomicU32::new(0));
    let daemon = Daemon::new(
        Config {
            roots: vec![roots],
            home: directory.clone(),
            volume: PathBuf::from("/System/Volumes/Data"),
            port_cli: free_port(),
            port_mcp: free_port(),
            charge_max: 60.0,
            pause_charge_s: 1,
            ..Default::default()
        },
        Probes {
            disk: Arc::new(FakeDisk {
                current: Mutex::new(Measurement {
                    free: 400 * GIB,
                    total: 1_862 * GIB,
                }),
                errors: Mutex::new(VecDeque::new()),
            }),
            processes: Arc::new(SteerableProcesses {
                rustc: rustc.clone(),
                charge: 100.0,
            }),
            clock: Arc::new(FakeClock { t: Mutex::new(now) }),
            notifier: Arc::new(FakeNotifier::default()),
        },
        directory.clone(),
    );
    daemon.set_inventory(Inventory {
        taken_at: 0,
        completed_at: None,
        partial: false,
        elements: vec![Element {
            path: target.to_string_lossy().into_owned(),
            kind: Kind::Target,
            bytes: 7 * GIB,
            last_write: 1,
            family: Family::NoKnownObstacle,
            obstacles: vec![],
        }],
    });
    let action = daemon.request_inventory(Requester::Automatic).await;
    assert_eq!(action, Action::FullScan);
    tokio::time::sleep(Duration::from_millis(100)).await;
    rustc.store(30, Ordering::SeqCst);
    daemon.tick().await;
    wait_for_inventory(&daemon, 0).await;
    let inv = daemon.inventory();
    assert!(inv.partial, "the cancelled scan stays partial");
    assert!(
        inv.elements
            .iter()
            .any(|e| e.path == target.to_string_lossy() && e.bytes == 7 * GIB),
        "the known size stays served: {inv:?}"
    );
    std::fs::remove_dir_all(&directory).ok();
}

struct SteerableProcesses {
    rustc: Arc<AtomicU32>,
    charge: f64,
}
impl ProcessProbe for SteerableProcesses {
    fn rustc(&self) -> u32 {
        self.rustc.load(Ordering::SeqCst)
    }
    fn compile_directories(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    fn load(&self) -> f64 {
        self.charge
    }
}
