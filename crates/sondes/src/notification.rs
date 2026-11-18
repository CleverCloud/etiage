use std::process::Command;

use super::traits::Notifieur;

/// Notification macOS via `osascript` : aucun framework supplémentaire.
/// Une notification qui échoue est journalisée, jamais propagée.
pub struct NotifieurMac;

fn echapper(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

impl Notifieur for NotifieurMac {
    fn notifier(&self, titre: &str, corps: &str) {
        let script = format!(
            "display notification {} with title {}",
            echapper(corps),
            echapper(titre)
        );
        match Command::new("osascript").arg("-e").arg(&script).status() {
            Ok(s) if s.success() => {}
            Ok(s) => tracing::warn!("notification macOS refusée, code {s}"),
            Err(e) => tracing::warn!("notification macOS impossible : {e}"),
        }
    }
}
