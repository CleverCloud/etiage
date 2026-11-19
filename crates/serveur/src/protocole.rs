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
        Err(_) => return r#"{"erreur":"requête illisible"}"#.into(),
    };
    match req.get("commande").and_then(|c| c.as_str()) {
        Some("etat") => {
            let inv = demon.inventaire();
            let plus_gros: Vec<Element> = inv.elements.iter().take(3).cloned().collect();
            serde_json::json!({ "etat": demon.etat(), "plus_gros": plus_gros }).to_string()
        }
        Some("inventaire") => {
            let forcer = req.get("forcer").and_then(|f| f.as_bool()).unwrap_or(false);
            let action = demon
                .demander_inventaire(Demandeur::Humain { forcer })
                .await;
            serde_json::json!({ "action": action, "inventaire": demon.inventaire() }).to_string()
        }
        Some("historique") => {
            let depuis = req.get("depuis_s").and_then(|v| v.as_u64()).unwrap_or(0);
            serde_json::json!({ "echantillons": demon.historique(depuis) }).to_string()
        }
        Some("acquitter") => {
            let pendant = req.get("pendant_s").and_then(|v| v.as_u64()).unwrap_or(0);
            demon.acquitter(pendant);
            serde_json::json!({ "jusqu_a": demon.acquitte_jusqu_a() }).to_string()
        }
        _ => r#"{"erreur":"commande inconnue"}"#.into(),
    }
}
