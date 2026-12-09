//! MCP server tests with a real rmcp client, against a daemon with probe doubles.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use etiage_coeur::{GIB, Sample};
use etiage_serveur::{Config, Daemon, Probes, serve_mcp};
use etiage_sondes::{Clock, DiskProbe, History, Measurement, Notifier, ProcessProbe};
use rmcp::model::{CallToolRequestParams, ReadResourceRequestParams};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::{ClientLifecycleMode, ClientServiceExt, ServiceExt};

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn tmp() -> PathBuf {
    // See `run_inventory`: keep the inventory thread schedulable.
    unsafe { std::env::set_var("ETIAGE_TEST_FOREGROUND_INVENTORY", "1") };
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!("etiage-mcp-{}-{}", std::process::id(), n))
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
}
impl DiskProbe for FakeDisk {
    fn measure(&self) -> io::Result<Measurement> {
        Ok(*self.current.lock().unwrap())
    }
}

struct FakeProcesses {
    rustc: u32,
}
impl ProcessProbe for FakeProcesses {
    fn rustc(&self) -> u32 {
        self.rustc
    }
    fn compile_directories(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    fn load(&self) -> f64 {
        0.0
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

struct FakeNotifier;
impl Notifier for FakeNotifier {
    fn notify(&self, _titre: &str, _corps: &str) {}
}

fn daemon_at(directory: &PathBuf, free_gib: u64, port_mcp: u16) -> (Arc<Daemon>, Arc<FakeClock>) {
    std::fs::create_dir_all(directory).unwrap();
    let config = Config {
        roots: vec![directory.join("racines")],
        home: directory.clone(),
        volume: PathBuf::from("/System/Volumes/Data"),
        port_cli: free_port(),
        port_mcp,
        ..Default::default()
    };
    std::fs::create_dir_all(directory.join("racines")).unwrap();
    let disk = Arc::new(FakeDisk {
        current: Mutex::new(Measurement {
            free: free_gib * GIB,
            total: 1_862 * GIB,
        }),
    });
    let clock = Arc::new(FakeClock {
        t: Mutex::new(1_800_000_000),
    });
    let probes = Probes {
        disk,
        processes: Arc::new(FakeProcesses { rustc: 0 }),
        clock: clock.clone(),
        notifier: Arc::new(FakeNotifier),
    };
    (
        Arc::new(Daemon::new(config, probes, directory.clone())),
        clock,
    )
}

async fn client(port: u16) -> rmcp::service::RunningService<rmcp::RoleClient, ()> {
    let transport = StreamableHttpClientTransport::from_uri(format!("http://127.0.0.1:{port}/mcp"));
    ().serve(transport).await.expect("MCP connection")
}

fn tool_call(name: &str, args: serde_json::Value) -> CallToolRequestParams {
    let mut p = CallToolRequestParams::default();
    p.name = std::borrow::Cow::Owned(name.to_string());
    p.arguments = args.as_object().cloned();
    p
}

fn json_text(result: &rmcp::model::CallToolResult) -> serde_json::Value {
    let text = result.content[0]
        .as_text()
        .expect("text content")
        .text
        .clone();
    serde_json::from_str(&text).expect("JSON in the content")
}

#[tokio::test]
async fn the_three_tools_are_listed() {
    let d = tmp();
    let port = free_port();
    let (daemon, _h) = daemon_at(&d, 400, port);
    let handle = tokio::spawn(serve_mcp(daemon, port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let client = client(port).await;
    let tools = client.list_tools(None).await.unwrap();
    let mut noms: Vec<&str> = tools.tools.iter().map(|t| t.name.as_ref()).collect();
    noms.sort();
    assert_eq!(noms, vec!["disk_history", "disk_recoverable", "disk_state"]);
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}

#[tokio::test]
async fn disk_state_returns_the_level_and_the_largest_items() {
    let d = tmp();
    let port = free_port();
    let (daemon, _h) = daemon_at(&d, 290, port);
    let handle = tokio::spawn(serve_mcp(daemon.clone(), port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    daemon.tick().await; // the first sample establishes the level
    let client = client(port).await;
    let r = client
        .call_tool(tool_call("disk_state", serde_json::json!({})))
        .await
        .unwrap();
    let v = json_text(&r);
    assert_eq!(v["state"]["niveau"], "attention");
    assert!(v["top_items"].as_array().unwrap().len() <= 3);
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}

#[tokio::test]
async fn inventory_age_is_null_until_an_inventory_has_been_taken() {
    let d = tmp();
    let port = free_port();
    // no tick(): no automatic inventory starts
    let (daemon, _h) = daemon_at(&d, 400, port);
    let handle = tokio::spawn(serve_mcp(daemon, port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let client = client(port).await;
    let r = client
        .call_tool(tool_call("disk_state", serde_json::json!({})))
        .await
        .unwrap();
    let v = json_text(&r);
    // taken_at == 0: the age would be a nonsense number, so it stays null
    assert!(v["inventory_age_s"].is_null());
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}

#[tokio::test]
async fn inventory_age_is_a_number_after_an_inventory() {
    let d = tmp();
    let port = free_port();
    let (daemon, h) = daemon_at(&d, 400, port);
    let handle = tokio::spawn(serve_mcp(daemon.clone(), port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let t0 = *h.t.lock().unwrap();
    daemon.set_inventory(etiage_coeur::Inventory {
        taken_at: t0,
        completed_at: Some(t0),
        ..Default::default()
    });
    *h.t.lock().unwrap() += 60; // 60 s later
    let client = client(port).await;
    let r = client
        .call_tool(tool_call("disk_state", serde_json::json!({})))
        .await
        .unwrap();
    let v = json_text(&r);
    assert_eq!(v["inventory_age_s"], 60);
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}

#[tokio::test]
async fn refresh_triggers_at_most_one_refresh_per_quarter_hour() {
    let d = tmp();
    let port = free_port();
    let (daemon, h) = daemon_at(&d, 400, port);
    let handle = tokio::spawn(serve_mcp(daemon.clone(), port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let client = client(port).await;
    let r1 = client
        .call_tool(tool_call(
            "disk_recoverable",
            serde_json::json!({"refresh": true}),
        ))
        .await
        .unwrap();
    assert_eq!(json_text(&r1)["action"], "rafraichissement");
    // set taken_at the way a refresh would (deterministic, even under high load)
    let t0 = *h.t.lock().unwrap();
    daemon.set_inventory(etiage_coeur::Inventory {
        taken_at: t0,
        completed_at: Some(t0),
        ..Default::default()
    });
    *h.t.lock().unwrap() += 60; // 60 s later
    let r2 = client
        .call_tool(tool_call(
            "disk_recoverable",
            serde_json::json!({"refresh": true}),
        ))
        .await
        .unwrap();
    assert_eq!(json_text(&r2)["action"], "rien");
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}

#[tokio::test]
async fn history_is_capped_at_200_points() {
    let d = tmp();
    let port = free_port();
    let (daemon, h) = daemon_at(&d, 400, port);
    // 2 880 samples over 24 h
    let hist = History::new(d.clone());
    let t0 = 1_800_000_000u64;
    for i in 0..2_880u64 {
        hist.append(&Sample {
            instant: t0 + i * 30,
            free: 400 * GIB - i,
            total: 1_862 * GIB,
            rustc: 0,
        })
        .unwrap();
    }
    *h.t.lock().unwrap() = t0 + 2_880 * 30;
    let handle = tokio::spawn(serve_mcp(daemon, port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let client = client(port).await;
    let r = client
        .call_tool(tool_call("disk_history", serde_json::json!({"hours": 24})))
        .await
        .unwrap();
    let v = json_text(&r);
    assert!(
        v["points"].as_array().unwrap().len() <= 200,
        "{}",
        v["points"].as_array().unwrap().len()
    );
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}

#[tokio::test]
async fn the_state_resource_can_be_read() {
    let d = tmp();
    let port = free_port();
    let (daemon, _h) = daemon_at(&d, 290, port);
    let handle = tokio::spawn(serve_mcp(daemon, port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let client = client(port).await;
    let r = client
        .call_tool(tool_call("disk_state", serde_json::json!({})))
        .await
        .unwrap();
    let tool_level = json_text(&r)["state"]["niveau"].clone();
    let res = client
        .read_resource(ReadResourceRequestParams::new("etiage://state"))
        .await
        .unwrap();
    let text = match &res.contents[0] {
        rmcp::model::ResourceContents::TextResourceContents { text, .. } => text.clone(),
        _ => panic!("text content expected"),
    };
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["state"]["niveau"], tool_level);
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}

/// A client on the protocol with `resources/subscribe` that unsubscribes
/// must stop receiving `resources/updated`.
#[tokio::test]
async fn an_unsubscribed_client_receives_no_more_updates() {
    let d = tmp();
    let port = free_port();
    std::fs::create_dir_all(d.join("racines")).unwrap();
    let disk = Arc::new(FakeDisk {
        current: Mutex::new(Measurement {
            free: 400 * GIB,
            total: 1_862 * GIB,
        }),
    });
    let clock = Arc::new(FakeClock {
        t: Mutex::new(1_800_000_000),
    });
    let daemon = Arc::new(Daemon::new(
        Config {
            roots: vec![d.join("racines")],
            home: d.clone(),
            volume: PathBuf::from("/System/Volumes/Data"),
            port_cli: free_port(),
            port_mcp: port,
            ..Default::default()
        },
        Probes {
            disk: disk.clone(),
            processes: Arc::new(FakeProcesses { rustc: 0 }),
            clock: clock.clone(),
            notifier: Arc::new(FakeNotifier),
        },
        d.clone(),
    ));
    let handle = tokio::spawn(serve_mcp(daemon.clone(), port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let count = Arc::new(AtomicU32::new(0));
    let transport = StreamableHttpClientTransport::from_uri(format!("http://127.0.0.1:{port}/mcp"));
    let client = UpdateCounter { n: count.clone() }
        .serve(transport)
        .await
        .expect("MCP connection");
    #[allow(deprecated)]
    client
        .subscribe(rmcp::model::SubscribeRequestParams::new("etiage://state"))
        .await
        .expect("subscribe");
    *disk.current.lock().unwrap() = Measurement {
        free: 290 * GIB,
        total: 1_862 * GIB,
    };
    daemon.tick().await;
    let start = std::time::Instant::now();
    while count.load(Ordering::SeqCst) < 1 {
        if start.elapsed() > Duration::from_secs(2) {
            panic!(
                "no notification after subscribe (n={})",
                count.load(Ordering::SeqCst)
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    #[allow(deprecated)]
    client
        .unsubscribe(rmcp::model::UnsubscribeRequestParams::new("etiage://state"))
        .await
        .expect("unsubscribe");
    *clock.t.lock().unwrap() += 30;
    *disk.current.lock().unwrap() = Measurement {
        free: 140 * GIB,
        total: 1_862 * GIB,
    };
    daemon.tick().await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        count.load(Ordering::SeqCst),
        1,
        "the unsubscribed client received another update"
    );
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}

struct UpdateCounter {
    n: Arc<AtomicU32>,
}

impl rmcp::ClientHandler for UpdateCounter {
    fn get_info(&self) -> rmcp::model::ClientConfig {
        rmcp::model::ClientConfig::default()
            .with_protocol_version(rmcp::model::ProtocolVersion::V_2025_06_18)
    }

    fn on_resource_updated(
        &self,
        _params: rmcp::model::ResourceUpdatedNotificationParam,
        _context: rmcp::service::NotificationContext<rmcp::RoleClient>,
    ) -> impl std::future::Future<Output = ()> + Send {
        self.n.fetch_add(1, Ordering::SeqCst);
        std::future::ready(())
    }
}

/// Protocol 2026-07-28: `subscriptions/listen` receives state while the
/// listen is open, and nothing after it is cancelled.
#[tokio::test]
async fn a_cancelled_listen_receives_no_more_updates() {
    let d = tmp();
    let port = free_port();
    std::fs::create_dir_all(d.join("racines")).unwrap();
    let disk = Arc::new(FakeDisk {
        current: Mutex::new(Measurement {
            free: 400 * GIB,
            total: 1_862 * GIB,
        }),
    });
    let clock = Arc::new(FakeClock {
        t: Mutex::new(1_800_000_000),
    });
    let daemon = Arc::new(Daemon::new(
        Config {
            roots: vec![d.join("racines")],
            home: d.clone(),
            volume: PathBuf::from("/System/Volumes/Data"),
            port_cli: free_port(),
            port_mcp: port,
            ..Default::default()
        },
        Probes {
            disk: disk.clone(),
            processes: Arc::new(FakeProcesses { rustc: 0 }),
            clock: clock.clone(),
            notifier: Arc::new(FakeNotifier),
        },
        d.clone(),
    ));
    let handle = tokio::spawn(serve_mcp(daemon.clone(), port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let transport = StreamableHttpClientTransport::from_uri(format!("http://127.0.0.1:{port}/mcp"));
    let client = rmcp::model::ClientConfig::default()
        .serve_with_lifecycle(
            transport,
            ClientLifecycleMode::Discover {
                preferred_versions: vec![rmcp::model::ProtocolVersion::V_2026_07_28],
            },
        )
        .await
        .expect("MCP connection");
    let mut listen = client
        .listen(
            rmcp::model::SubscriptionFilter::builder()
                .resource_subscriptions(["etiage://state"])
                .build(),
        )
        .await
        .expect("listen on etiage://state");
    *disk.current.lock().unwrap() = Measurement {
        free: 290 * GIB,
        total: 1_862 * GIB,
    };
    daemon.tick().await;
    let first = tokio::time::timeout(Duration::from_secs(2), listen.next())
        .await
        .expect("the first update did not arrive")
        .expect("listen stream")
        .expect("notification");
    assert!(
        matches!(
            first,
            rmcp::model::ServerNotification::ResourceUpdatedNotification(_)
        ),
        "{first:?}"
    );
    listen.cancel().await.expect("cancel");
    *clock.t.lock().unwrap() += 30;
    *disk.current.lock().unwrap() = Measurement {
        free: 140 * GIB,
        total: 1_862 * GIB,
    };
    daemon.tick().await;
    let after = tokio::time::timeout(Duration::from_millis(400), listen.next()).await;
    assert!(
        after.is_err() || matches!(after, Ok(Ok(None))),
        "the cancelled listen received more: {after:?}"
    );
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}
