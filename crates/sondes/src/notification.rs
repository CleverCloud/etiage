use std::process::Command;

use super::traits::Notifier;

/// macOS notification via `osascript`: no extra framework.
/// A notification that fails is logged, never propagated.
pub struct MacNotifier;

fn escape(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

impl Notifier for MacNotifier {
    fn notify(&self, title: &str, body: &str) {
        let script = format!(
            "display notification {} with title {}",
            escape(body),
            escape(title)
        );
        match Command::new("osascript").arg("-e").arg(&script).status() {
            Ok(status) if status.success() => {}
            Ok(status) => tracing::warn!("macOS notification refused, status {status}"),
            Err(error) => tracing::warn!("macOS notification impossible: {error}"),
        }
    }
}
