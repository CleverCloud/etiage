use std::sync::Arc;

use etiage_coeur::{Element, Requester};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use super::daemon::Daemon;

/// Maximum size of a command line: 1 MiB. Beyond that the connection is
/// closed without a reply, so a local process cannot fill memory.
pub const MAX_LINE_BYTES: u64 = 1024 * 1024;

/// Reads a single line. If no newline is seen within the first
/// `MAX_LINE_BYTES` bytes, the line is rejected (`None`) and the
/// connection is closed without a reply.
async fn read_line<R: tokio::io::AsyncRead + Unpin>(reader: R) -> Option<String> {
    let mut reader = BufReader::new(reader.take(MAX_LINE_BYTES + 1));
    let mut buf = String::new();
    let n = reader.read_line(&mut buf).await.ok()?;
    if n == 0 || !buf.ends_with('\n') {
        return None;
    }
    buf.pop();
    if buf.ends_with('\r') {
        buf.pop();
    }
    Some(buf)
}

/// Command protocol: one JSON line each way, then the connection closes.
pub async fn handle_connection(daemon: Arc<Daemon>, stream: TcpStream) {
    let (reader, mut writer) = stream.into_split();
    if let Some(line) = read_line(reader).await {
        let reply = reply(&daemon, &line).await;
        let _ = writer.write_all(format!("{reply}\n").as_bytes()).await;
    }
}

pub async fn reply(daemon: &Arc<Daemon>, line: &str) -> String {
    let req: serde_json::Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return r#"{"error":"unreadable request"}"#.into(),
    };
    match req.get("command").and_then(|c| c.as_str()) {
        Some("state") => {
            let inventory = daemon.inventory();
            let top: Vec<Element> = inventory.elements.iter().take(3).cloned().collect();
            serde_json::json!({ "state": daemon.state(), "top_items": top }).to_string()
        }
        Some("inventory") => {
            let force = req.get("force").and_then(|f| f.as_bool()).unwrap_or(false);
            let action = daemon.request_inventory(Requester::Human { force }).await;
            serde_json::json!({ "action": action, "inventory": daemon.inventory() }).to_string()
        }
        Some("history") => {
            let since = req.get("since_s").and_then(|v| v.as_u64()).unwrap_or(0);
            serde_json::json!({ "samples": daemon.history(since) }).to_string()
        }
        Some("acknowledge") => {
            let for_s = req.get("for_s").and_then(|v| v.as_u64()).unwrap_or(0);
            daemon.acknowledge(for_s);
            serde_json::json!({ "until": daemon.acknowledged_until() }).to_string()
        }
        _ => r#"{"error":"unknown command"}"#.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncWriteExt, duplex};

    #[tokio::test]
    async fn a_normal_line_is_read() {
        let (mut client, server) = duplex(64 * 1024);
        client
            .write_all(b"{\"command\":\"state\"}\n")
            .await
            .unwrap();
        let line = read_line(server).await;
        assert_eq!(line.as_deref(), Some("{\"command\":\"state\"}"));
    }

    #[tokio::test]
    async fn a_line_that_is_too_long_is_dropped_and_the_connection_closes() {
        // The buffer is large enough that the write does not block: the
        // reader stops at the 1 MiB ceiling and closes.
        let (mut client, server) = duplex(4 * 1024 * 1024);
        client
            .write_all(&vec![b'x'; 2 * 1024 * 1024])
            .await
            .unwrap();
        client.shutdown().await.unwrap();
        let line = read_line(server).await;
        assert!(line.is_none(), "{line:?}");
    }

    #[test]
    fn an_unknown_command_returns_a_json_error() {
        let daemon = std::sync::Arc::new(crate::Daemon::new(
            crate::Config::default(),
            crate::Probes {
                disk: std::sync::Arc::new(DummyDisk),
                processes: std::sync::Arc::new(DummyProc),
                clock: std::sync::Arc::new(DummyClock),
                notifier: std::sync::Arc::new(DummyNotifier),
            },
            std::env::temp_dir().join(format!("etiage-protocol-{}", std::process::id())),
        ));
        let response = futures_block_on(reply(&daemon, "not json"));
        assert!(response.contains("\"error\""), "{response}");
        let response = futures_block_on(reply(&daemon, "{\"command\":\"nope\"}"));
        assert!(response.contains("unknown command"), "{response}");
    }

    fn futures_block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future)
    }

    struct DummyDisk;
    impl etiage_sondes::DiskProbe for DummyDisk {
        fn measure(&self) -> std::io::Result<etiage_sondes::Measurement> {
            Ok(etiage_sondes::Measurement {
                free: 400 * (1 << 30),
                total: 1_862 * (1 << 30),
            })
        }
    }
    struct DummyProc;
    impl etiage_sondes::ProcessProbe for DummyProc {
        fn rustc(&self) -> u32 {
            0
        }
        fn compile_directories(&self) -> Vec<std::path::PathBuf> {
            vec![]
        }
        fn load(&self) -> f64 {
            0.0
        }
    }
    struct DummyClock;
    impl etiage_sondes::Clock for DummyClock {
        fn now(&self) -> u64 {
            1_800_000_000
        }
    }
    struct DummyNotifier;
    impl etiage_sondes::Notifier for DummyNotifier {
        fn notify(&self, _title: &str, _body: &str) {}
    }
}
