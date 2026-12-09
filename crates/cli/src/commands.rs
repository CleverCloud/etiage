//! CLI commands: one JSON line each way to the daemon on 127.0.0.1:port_cli.

use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use etiage_coeur::{
    Element, Family, GIB, Inventory, Level, Obstacle, Sample, State, format_duration,
    format_number, parse_duration,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// Data directory of the daemon.
pub fn data_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"));
    home.join("Library/Application Support/etiage")
}

/// Sends one request to the daemon and returns the response line.
pub async fn request(port: u16, request: &Value) -> io::Result<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    stream
        .write_all(format!("{}\n", serde_json::to_string(request)?).as_bytes())
        .await?;
    let mut lines = BufReader::new(stream).lines();
    match lines.next_line().await? {
        Some(line) => Ok(line),
        None => Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "empty response",
        )),
    }
}

/// Exit code of `status`: 0 ok, 1 attention, 2 alerte, 3 critique,
/// 4 daemon unreachable.
pub fn code_for_level(level: Option<Level>) -> u8 {
    match level {
        Some(Level::Ok) => 0,
        Some(Level::Attention) => 1,
        Some(Level::Alerte) => 2,
        Some(Level::Critique) => 3,
        None => 4,
    }
}

/// One line for `status`.
/// `alerte — 148 GiB free of 1 862 (7%), about 2 h 10 until full, compile wave (30 rustc)`.
pub fn status_line(state: Option<&State>) -> String {
    let Some(state) = state else {
        return "ok — no measurement yet".into();
    };
    let mut line = format!(
        "{} — {} GiB free of {} ({}%)",
        state.level.name(),
        format_number(state.free / GIB),
        format_number(state.total / GIB),
        (state.free * 100).checked_div(state.total).unwrap_or(0),
    );
    if let Some(remaining) = state.remaining_s {
        line += &format!(", about {} until full", format_duration(remaining));
    }
    if state.in_wave {
        line += &format!(", compile wave ({} rustc)", state.rustc);
    }
    line
}

/// One line for `inventory`: size, age, family, obstacles, path.
pub fn inventory_line(element: &Element, now: u64) -> String {
    let age = now.saturating_sub(element.last_write);
    let obstacles: Vec<String> = element.obstacles.iter().map(obstacle_text).collect();
    format!(
        "{} GiB, {} ago, {}, {}, {}",
        format_number(element.bytes / GIB),
        format_duration(age),
        family_text(element.family),
        if obstacles.is_empty() {
            "no obstacle".to_string()
        } else {
            obstacles.join("; ")
        },
        element.path,
    )
}

fn family_text(family: Family) -> &'static str {
    match family {
        Family::NoKnownObstacle => "no_known_obstacle",
        Family::Obstacle => "obstacle",
        Family::Unknown => "unknown",
    }
}

fn obstacle_text(obstacle: &Obstacle) -> String {
    match obstacle {
        Obstacle::BuildInProgress => "build in progress".into(),
        Obstacle::ReferencedByService { plist } => format!("referenced by service {plist}"),
        Obstacle::Uncommitted { files } => format!("{files} uncommitted files"),
        Obstacle::Unpushed { commits } => format!("{commits} unpushed commits"),
        Obstacle::Lock => "lock held".into(),
    }
}

/// Parses a `state` response. The envelope keys are `state` and `top_items`;
/// the fields inside stay the French wire names.
pub fn parse_state(response: &str) -> Option<(Option<State>, Vec<Element>)> {
    let value: Value = serde_json::from_str(response).ok()?;
    let state = value.get("state").and_then(|state| {
        if state.is_null() {
            None
        } else {
            serde_json::from_value(state.clone()).ok()
        }
    });
    let top_items = value
        .get("top_items")
        .and_then(|items| serde_json::from_value(items.clone()).ok())
        .unwrap_or_default();
    Some((state, top_items))
}

pub async fn status(port: u16, as_json: bool) -> ExitCode {
    match request(port, &json!({"command": "state"})).await {
        Ok(response) => {
            let (state, _) = parse_state(&response).unwrap_or((None, vec![]));
            if as_json {
                let value: Value = serde_json::from_str(&response).unwrap_or(Value::Null);
                println!(
                    "{}",
                    serde_json::to_string_pretty(&value).unwrap_or(response)
                );
            } else {
                println!("{}", status_line(state.as_ref()));
            }
            ExitCode::from(code_for_level(state.map(|state| state.level)))
        }
        Err(_) => {
            eprintln!("etiage: daemon not responding on port {port}");
            ExitCode::from(4)
        }
    }
}

pub async fn inventory(port: u16, force: bool, as_json: bool, now: u64) -> ExitCode {
    match request(port, &json!({"command": "inventory", "force": force})).await {
        Ok(response) => {
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &serde_json::from_str::<Value>(&response).unwrap_or(Value::Null)
                    )
                    .unwrap_or(response)
                );
            } else {
                let value: Value = serde_json::from_str(&response).unwrap_or(Value::Null);
                let inventory: Inventory =
                    serde_json::from_value(value.get("inventory").cloned().unwrap_or(Value::Null))
                        .unwrap_or_default();
                for element in &inventory.elements {
                    println!("{}", inventory_line(element, now));
                }
                if inventory.partial {
                    eprintln!("etiage: partial inventory (last scan incomplete)");
                }
            }
            ExitCode::from(0)
        }
        Err(_) => {
            eprintln!("etiage: daemon not responding on port {port}");
            ExitCode::from(4)
        }
    }
}

pub async fn history(port: u16, since: Option<&str>, as_json: bool, now: u64) -> ExitCode {
    let span = match since {
        Some(text) => match parse_duration(text) {
            Some(span) => span,
            None => {
                eprintln!("etiage: unreadable duration \"{text}\" (ex. 30min, 4h, 2d)");
                return ExitCode::from(2);
            }
        },
        None => 24 * 3_600,
    };
    let since_s = now.saturating_sub(span);
    match request(port, &json!({"command": "history", "since_s": since_s})).await {
        Ok(response) => {
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &serde_json::from_str::<Value>(&response).unwrap_or(Value::Null)
                    )
                    .unwrap_or(response)
                );
            } else {
                let value: Value = serde_json::from_str(&response).unwrap_or(Value::Null);
                let samples: Vec<Sample> =
                    serde_json::from_value(value.get("samples").cloned().unwrap_or(Value::Null))
                        .unwrap_or_default();
                for sample in &samples {
                    println!(
                        "{}  {} GiB  rustc={}",
                        sample.instant,
                        sample.free / GIB,
                        sample.rustc
                    );
                }
            }
            ExitCode::from(0)
        }
        Err(_) => {
            eprintln!("etiage: daemon not responding on port {port}");
            ExitCode::from(4)
        }
    }
}

pub async fn acknowledge(port: u16, duration: &str, now: u64) -> ExitCode {
    let Some(span) = parse_duration(duration) else {
        eprintln!("etiage: unreadable duration \"{duration}\" (ex. 30min, 4h, 2d)");
        return ExitCode::from(2);
    };
    match request(port, &json!({"command": "acknowledge", "for_s": span})).await {
        Ok(response) => {
            let value: Value = serde_json::from_str(&response).unwrap_or(Value::Null);
            let until = value
                .get("until")
                .and_then(|until| until.as_u64())
                .unwrap_or(now + span);
            println!("reminders snoozed until {until}");
            ExitCode::from(0)
        }
        Err(_) => {
            eprintln!("etiage: daemon not responding on port {port}");
            ExitCode::from(4)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use etiage_coeur::Kind;
    use tokio::net::TcpListener;

    /// Stands in for the daemon: one fixed JSON line per connection, so the
    /// test does not need a real daemon.
    async fn fake_server(response: String) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let response = response.clone();
                tokio::spawn(async move {
                    let (reader, mut writer) = stream.into_split();
                    let mut lines = BufReader::new(reader).lines();
                    let _ = lines.next_line().await;
                    let _ = writer.write_all(format!("{response}\n").as_bytes()).await;
                });
            }
        });
        port
    }

    /// Wire JSON keeps the French field names inside `state`.
    fn state_json(level: &str, free_gib: u64) -> String {
        format!(
            "{{\"state\": {{\"niveau\": \"{level}\", \"depuis\": 0, \"libres\": {}, \"total\": {}, \"debit_court\": null, \"debit_long\": null, \"restant_s\": null, \"en_vague\": false, \"rustc\": 0}}, \"top_items\": []}}",
            free_gib * GIB,
            1_862 * GIB
        )
    }

    #[tokio::test]
    async fn status_exits_with_the_code_of_the_level() {
        let port = fake_server(state_json("alerte", 148)).await;
        assert_eq!(status(port, false).await, ExitCode::from(2));
        let port = fake_server(state_json("critique", 40)).await;
        assert_eq!(status(port, false).await, ExitCode::from(3));
        let port = fake_server(state_json("ok", 400)).await;
        assert_eq!(status(port, false).await, ExitCode::from(0));
    }

    #[tokio::test]
    async fn status_exits_4_when_the_daemon_is_down() {
        // Bind and drop, so the port is closed rather than served.
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            drop(listener);
            port
        };
        assert_eq!(status(port, false).await, ExitCode::from(4));
    }

    #[tokio::test]
    async fn status_json_deserializes_with_its_level() {
        let port = fake_server(state_json("attention", 290)).await;
        let response = request(port, &json!({"command": "state"})).await.unwrap();
        let (state, top_items) = parse_state(&response).unwrap();
        assert_eq!(state.unwrap().level, Level::Attention);
        assert!(top_items.is_empty());
    }

    #[test]
    fn durations_format_as_minutes_hours_and_days() {
        assert_eq!(format_duration(7_800), "2 h 10");
        assert_eq!(format_duration(2_700), "45 min");
        assert_eq!(format_duration(273_600), "3 d 4 h");
    }

    #[test]
    fn argument_durations_are_understood() {
        assert_eq!(parse_duration("4h"), Some(14_400));
        assert_eq!(parse_duration("30min"), Some(1_800));
        assert_eq!(parse_duration("2d"), Some(172_800));
        assert_eq!(parse_duration("nope"), None);
    }

    #[test]
    fn the_status_line_shows_the_level_free_space_and_the_compile_wave() {
        let state = State {
            level: Level::Alerte,
            since: 0,
            free: 148 * GIB,
            total: 1_862 * GIB,
            short_rate: Some(1.0),
            long_rate: None,
            remaining_s: Some(7_800),
            in_wave: true,
            rustc: 30,
        };
        let line = status_line(Some(&state));
        assert!(line.contains("alerte"), "{line}");
        assert!(line.contains("148 GiB free of 1 862"), "{line}");
        assert!(line.contains("about 2 h 10 until full"), "{line}");
        assert!(line.contains("compile wave (30 rustc)"), "{line}");
        assert_eq!(status_line(None), "ok — no measurement yet");
    }

    #[test]
    fn the_inventory_line_shows_why_the_item_is_blocked() {
        let element = Element {
            path: "/x/p/target".into(),
            kind: Kind::Target,
            bytes: 101 * GIB,
            last_write: 1_000,
            family: Family::Obstacle,
            obstacles: vec![Obstacle::BuildInProgress],
        };
        let line = inventory_line(&element, 1_000 + 2_700);
        assert!(line.contains("build in progress"), "{line}");
        assert!(line.contains("101 GiB"), "{line}");
        assert!(line.contains("/x/p/target"), "{line}");
        assert!(line.contains("obstacle"), "{line}");
    }
}
