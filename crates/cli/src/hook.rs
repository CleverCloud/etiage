//! `etiage hook claude-code`: output for a harness hook (SessionStart and
//! UserPromptSubmit of Claude Code). Reads the harness JSON on stdin, asks
//! the daemon, and writes only when there is something to say.
//!
//! A hook must not block or fail a session: always exit 0, never stderr,
//! at most 500 ms waiting on the daemon.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

use etiage_coeur::{Element, GIB, Level, State, format_duration, format_number, item_name};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::commands::{parse_state, request};

/// Session memory: `sessions.json` in the data directory, a table
/// `session_id -> { niveau, vu_a }`, rewritten in full on each change.
/// Entries older than 7 days are omitted from the rewrite. No file is deleted.
/// The rewrite stays non-atomic: a crash can only lose the session note.
#[derive(Serialize, Deserialize, Default)]
pub struct Sessions {
    pub sessions: HashMap<String, SessionSeen>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct SessionSeen {
    #[serde(rename = "niveau")]
    pub level: Level,
    #[serde(rename = "vu_a")]
    pub seen_at: u64,
}

pub fn load_sessions(data_dir: &Path) -> Sessions {
    std::fs::read_to_string(data_dir.join("sessions.json"))
        .ok()
        .and_then(|contents| serde_json::from_str(&contents).ok())
        .unwrap_or_default()
}

pub fn save_sessions(data_dir: &Path, sessions: &Sessions, now: u64) {
    let mut sessions = Sessions {
        sessions: sessions.sessions.clone(),
    };
    sessions
        .sessions
        .retain(|_, seen| now.saturating_sub(seen.seen_at) <= 7 * 86_400);
    if let Ok(json) = serde_json::to_string(&sessions) {
        let _ = std::fs::write(data_dir.join("sessions.json"), json);
    }
}

/// Should this session be told? Yes when the current level differs from the
/// last level told to this session. A session never seen is treated as
/// having already heard `ok`.
pub fn should_speak(sessions: &Sessions, session_id: &str, level: Level) -> bool {
    sessions
        .sessions
        .get(session_id)
        .map(|seen| seen.level != level)
        .unwrap_or(level != Level::Ok)
}

/// English word for the hook text. The agent model reads this; the wire
/// token (`alerte`, `critique`) stays on the level itself.
fn level_label(level: Level) -> &'static str {
    match level {
        Level::Ok => "OK",
        Level::Attention => "WARNING",
        Level::Alerte => "ALERT",
        Level::Critique => "CRITICAL",
    }
}

/// Text for a level of at least `attention` (hook output, in English).
pub fn alert_text(state: &State, largest: &[Element]) -> String {
    let mut text = format!(
        "[etiage] Disk {}: {} GiB free of {}",
        level_label(state.level),
        format_number(state.free / GIB),
        format_number(state.total / GIB),
    );
    if let Some(remaining) = state.remaining_s {
        text += &format!(", about {} until full.", format_duration(remaining));
    } else {
        text.push('.');
    }
    if !largest.is_empty() {
        let items: Vec<String> = largest
            .iter()
            .map(|element| {
                format!(
                    "{} ({} GiB)",
                    item_name(&element.path),
                    format_number(element.bytes / GIB)
                )
            })
            .collect();
        text += &format!("\nLargest recoverable items: {}", items.join(", "));
    }
    text += "\nBefore deleting anything, call the MCP tool disk_recoverable: it reports
known obstacles (build in progress, service, unpushed work).
etiage deletes nothing and does not authorize deleting anything.";
    text
}

/// Text when the disk is back to normal.
pub fn normal_text(state: &State) -> String {
    format!(
        "[etiage] Disk back to normal: {} GiB free.",
        state.free / GIB
    )
}

/// Core of the hook, pure: given the harness input and the daemon's `state`
/// response, returns the text to show (empty when there is nothing to say)
/// and updates the session memory.
pub fn handle(input: &str, response: Option<&str>, sessions: &mut Sessions, now: u64) -> String {
    let Ok(value) = serde_json::from_str::<Value>(input) else {
        return String::new(); // unreadable input: stay silent
    };
    let Some(session_id) = value
        .get("session_id")
        .and_then(|session| session.as_str())
        .map(str::to_string)
    else {
        return String::new();
    };
    let Some(response) = response else {
        return String::new(); // daemon unreachable: stay silent
    };
    let Some((state, largest)) = parse_state(response) else {
        return String::new();
    };
    let Some(state) = state else {
        return String::new();
    };
    if !should_speak(sessions, &session_id, state.level) {
        return String::new();
    }
    let text = if state.level >= Level::Attention {
        alert_text(&state, &largest)
    } else {
        normal_text(&state)
    };
    sessions.sessions.insert(
        session_id,
        SessionSeen {
            level: state.level,
            seen_at: now,
        },
    );
    text
}

/// Reads stdin, asks the daemon (500 ms max), and returns the text if any.
/// Never returns an error: the caller guarantees exit code 0.
pub async fn run_claude_code_hook(port: u16, data_dir: &Path, now: u64) -> String {
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let query = json!({"command": "state"});
    let response =
        match tokio::time::timeout(Duration::from_millis(500), request(port, &query)).await {
            Ok(Ok(response)) => Some(response),
            _ => None,
        };
    let mut sessions = load_sessions(data_dir);
    let text = handle(&input, response.as_deref(), &mut sessions, now);
    if !text.is_empty() {
        save_sessions(data_dir, &sessions, now);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use etiage_coeur::GIB;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn tmp() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("etiage-hook-{}-{}", std::process::id(), n))
    }

    fn input(session: &str) -> String {
        json!({"session_id": session, "hook_event_name": "SessionStart"}).to_string()
    }

    /// Wire JSON keeps the French field names inside `state`.
    fn response(level: &str, free_gib: u64) -> String {
        format!(
            "{{\"state\": {{\"niveau\": \"{level}\", \"depuis\": 0, \"libres\": {}, \"total\": {}, \"debit_court\": null, \"debit_long\": null, \"restant_s\": null, \"en_vague\": false, \"rustc\": 0}}, \"top_items\": []}}",
            free_gib * GIB,
            1_862 * GIB
        )
    }

    #[test]
    fn a_new_session_on_a_healthy_disk_hears_nothing() {
        let mut sessions = Sessions::default();
        assert_eq!(
            handle(
                &input("s1"),
                Some(&response("ok", 400)),
                &mut sessions,
                1000
            ),
            ""
        );
    }

    #[test]
    fn a_new_session_in_alert_is_warned() {
        let mut sessions = Sessions::default();
        let text = handle(
            &input("s1"),
            Some(&response("alerte", 148)),
            &mut sessions,
            1000,
        );
        assert!(text.contains("ALERT"), "{text}");
        assert!(text.contains("148 GiB free of 1 862"), "{text}");
    }

    #[test]
    fn alert_text_includes_the_total_and_names_items_by_two_components() {
        let state = State {
            level: Level::Alerte,
            since: 0,
            free: 148 * GIB,
            total: 1_862 * GIB,
            short_rate: None,
            long_rate: None,
            remaining_s: Some(7_800),
            in_wave: false,
            rustc: 0,
        };
        let largest = vec![Element {
            path: "/Users/ada/src/api/integration".into(),
            kind: etiage_coeur::Kind::Target,
            bytes: 101 * GIB,
            last_write: 0,
            family: etiage_coeur::Family::NoKnownObstacle,
            obstacles: vec![],
        }];
        let text = alert_text(&state, &largest);
        assert!(text.contains("148 GiB free of 1 862"), "{text}");
        assert!(text.contains("about 2 h 10 until full"), "{text}");
        assert!(text.contains("api/integration (101 GiB)"), "{text}");
        assert!(!text.contains("/Users/ada"), "{text}");
    }

    #[test]
    fn the_hook_does_not_repeat_itself() {
        let mut sessions = Sessions::default();
        let response = response("alerte", 148);
        assert!(!handle(&input("s1"), Some(&response), &mut sessions, 1000).is_empty());
        assert_eq!(
            handle(&input("s1"), Some(&response), &mut sessions, 1030),
            ""
        );
    }

    #[test]
    fn a_level_change_is_said_once() {
        let mut sessions = Sessions::default();
        assert!(
            !handle(
                &input("s1"),
                Some(&response("alerte", 148)),
                &mut sessions,
                1000
            )
            .is_empty()
        );
        let text = handle(
            &input("s1"),
            Some(&response("critique", 40)),
            &mut sessions,
            1030,
        );
        assert!(text.contains("CRITICAL"), "{text}");
        assert_eq!(
            handle(
                &input("s1"),
                Some(&response("critique", 40)),
                &mut sessions,
                1060
            ),
            ""
        );
    }

    #[test]
    fn the_return_to_normal_is_said() {
        let mut sessions = Sessions::default();
        handle(
            &input("s1"),
            Some(&response("alerte", 148)),
            &mut sessions,
            1000,
        );
        let text = handle(
            &input("s1"),
            Some(&response("ok", 412)),
            &mut sessions,
            2000,
        );
        assert!(text.contains("back to normal"), "{text}");
        assert!(text.contains("412 GiB free"), "{text}");
    }

    #[test]
    fn two_sessions_are_independent() {
        let mut sessions = Sessions::default();
        let response = response("alerte", 148);
        assert!(!handle(&input("A"), Some(&response), &mut sessions, 1000).is_empty());
        assert!(!handle(&input("B"), Some(&response), &mut sessions, 1001).is_empty());
    }

    #[test]
    fn unreadable_input_does_not_fail() {
        let mut sessions = Sessions::default();
        assert_eq!(
            handle(
                "not json",
                Some(&response("alerte", 148)),
                &mut sessions,
                1000
            ),
            ""
        );
        assert_eq!(handle("not json", None, &mut sessions, 1000), "");
    }

    #[test]
    fn without_a_daemon_response_the_hook_stays_silent() {
        let mut sessions = Sessions::default();
        assert_eq!(handle(&input("s1"), None, &mut sessions, 1000), "");
    }

    #[tokio::test]
    async fn without_a_daemon_the_hook_stays_silent() {
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            drop(listener);
            port
        };
        let dir = tmp();
        std::fs::create_dir_all(&dir).unwrap();
        // The network half only: `run_claude_code_hook` also reads stdin.
        let response = match tokio::time::timeout(
            Duration::from_millis(500),
            request(port, &json!({"command": "state"})),
        )
        .await
        {
            Ok(Ok(response)) => Some(response),
            _ => None,
        };
        let mut sessions = load_sessions(&dir);
        let text = handle(&input("s1"), response.as_deref(), &mut sessions, 1000);
        assert_eq!(text, "");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn session_memory_is_rewritten_and_keeps_seven_days() {
        let dir = tmp();
        std::fs::create_dir_all(&dir).unwrap();
        let now = 10_000_000u64;
        let mut sessions = Sessions::default();
        sessions.sessions.insert(
            "old".into(),
            SessionSeen {
                level: Level::Alerte,
                seen_at: now - 8 * 86_400,
            },
        );
        sessions.sessions.insert(
            "recent".into(),
            SessionSeen {
                level: Level::Alerte,
                seen_at: now - 6 * 86_400,
            },
        );
        save_sessions(&dir, &sessions, now);
        let loaded = load_sessions(&dir);
        assert!(!loaded.sessions.contains_key("old"));
        assert!(loaded.sessions.contains_key("recent"));
        assert!(dir.join("sessions.json").exists());
        std::fs::remove_dir_all(&dir).ok();
    }
}
