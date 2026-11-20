use std::sync::Arc;

use etiage_coeur::{Demandeur, Element};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use super::demon::Demon;

/// Protocole de la commande : une ligne JSON dans chaque sens, puis fermeture.
pub async fn gerer_connexion(demon: Arc<Demon>, stream: TcpStream) {
    let (reader, mut writer) = stream.into_split();
    let mut lignes = BufReader::new(reader).lines();
    if let Ok(Some(ligne)) = lignes.next_line().await {
        let rep = repondre(&demon, &ligne).await;
        let _ = writer.write_all(format!("{rep}\n").as_bytes()).await;
    }
}

pub async fn repondre(demon: &Arc<Demon>, ligne: &str) -> String {
    let req: serde_json::Value = match serde_json::from_str(ligne) {
        Ok(v) => v,
        Err(_) => return r#"{"error":"unreadable request"}"#.into(),
    };
    match req.get("command").and_then(|c| c.as_str()) {
        Some("state") => {
            let inv = demon.inventaire();
            let plus_gros: Vec<Element> = inv.elements.iter().take(3).cloned().collect();
            serde_json::json!({ "state": demon.etat(), "top_items": plus_gros }).to_string()
        }
        Some("inventory") => {
            let forcer = req.get("force").and_then(|f| f.as_bool()).unwrap_or(false);
            let action = demon
                .demander_inventaire(Demandeur::Humain { forcer })
                .await;
            serde_json::json!({ "action": action, "inventory": demon.inventaire() }).to_string()
        }
        Some("history") => {
            let depuis = req.get("since_s").and_then(|v| v.as_u64()).unwrap_or(0);
            serde_json::json!({ "samples": demon.historique(depuis) }).to_string()
        }
        Some("acknowledge") => {
            let pendant = req.get("for_s").and_then(|v| v.as_u64()).unwrap_or(0);
            demon.acquitter(pendant);
            serde_json::json!({ "until": demon.acquitte_jusqu_a() }).to_string()
        }
        _ => r#"{"error":"unknown command"}"#.into(),
    }
}
