use std::sync::Arc;

use etiage_coeur::{Demandeur, Element};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use super::demon::Demon;

/// Taille maximale d'une ligne de commande : 1 Mio. Au-delà, la connexion est
/// fermée sans réponse (évite qu'un processus local ne sature la mémoire).
pub const TAILLE_MAX_LIGNE: u64 = 1024 * 1024;

/// Lit une seule ligne. Si aucune fin de ligne n'est vue dans les
/// `TAILLE_MAX_LIGNE` premiers octets, la ligne est rejetée (`None`) :
/// la connexion est alors fermée sans réponse.
async fn lire_ligne<R: tokio::io::AsyncRead + Unpin>(reader: R) -> Option<String> {
    let mut reader = BufReader::new(reader.take(TAILLE_MAX_LIGNE + 1));
    let mut buf = String::new();
    let n = reader.read_line(&mut buf).await.ok()?;
    if n == 0 || !buf.ends_with('\n') {
        return None; // EOF immédiat, ou ligne trop longue (tronquée au plafond)
    }
    buf.pop(); // le \n
    if buf.ends_with('\r') {
        buf.pop();
    }
    Some(buf)
}

/// Protocole de la commande : une ligne JSON dans chaque sens, puis fermeture.
pub async fn gerer_connexion(demon: Arc<Demon>, stream: TcpStream) {
    let (reader, mut writer) = stream.into_split();
    if let Some(ligne) = lire_ligne(reader).await {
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

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncWriteExt, duplex};

    #[tokio::test]
    async fn une_ligne_normale_est_lue() {
        let (mut client, srv) = duplex(64 * 1024);
        client
            .write_all(b"{\"command\":\"state\"}\n")
            .await
            .unwrap();
        let l = lire_ligne(srv).await;
        assert_eq!(l.as_deref(), Some("{\"command\":\"state\"}"));
    }

    #[tokio::test]
    async fn une_ligne_trop_longue_est_tronquee_et_ferme_sans_reponse() {
        // Tampon assez grand pour que l'écriture ne bloque pas : le lecteur
        // s'arrête au plafond de 1 Mio et ferme.
        let (mut client, srv) = duplex(4 * 1024 * 1024);
        // 2 Mio sans retour à la ligne, puis EOF
        client
            .write_all(&vec![b'x'; 2 * 1024 * 1024])
            .await
            .unwrap();
        client.shutdown().await.unwrap();
        let l = lire_ligne(srv).await;
        assert!(l.is_none(), "{l:?}");
    }

    #[test]
    fn une_commande_inconnue_rend_une_erreur_json() {
        let demon = std::sync::Arc::new(crate::Demon::new(
            crate::Config::default(),
            crate::Sondes {
                disque: std::sync::Arc::new(DummyDisque),
                processus: std::sync::Arc::new(DummyProc),
                horloge: std::sync::Arc::new(DummyHorloge),
                notifieur: std::sync::Arc::new(DummyNotif),
            },
            std::env::temp_dir().join(format!("etiage-protocole-{}", std::process::id())),
        ));
        let rep = futures_block_on(repondre(&demon, "pas du json"));
        assert!(rep.contains("\"error\""), "{rep}");
        let rep = futures_block_on(repondre(&demon, "{\"command\":\"inconnu\"}"));
        assert!(rep.contains("unknown command"), "{rep}");
    }

    fn futures_block_on<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(f)
    }

    struct DummyDisque;
    impl etiage_sondes::SondeDisque for DummyDisque {
        fn mesurer(&self) -> std::io::Result<etiage_sondes::Mesure> {
            Ok(etiage_sondes::Mesure {
                libres: 400 * (1 << 30),
                total: 1_862 * (1 << 30),
            })
        }
    }
    struct DummyProc;
    impl etiage_sondes::SondeProcessus for DummyProc {
        fn rustc(&self) -> u32 {
            0
        }
        fn repertoires_de_compilation(&self) -> Vec<std::path::PathBuf> {
            vec![]
        }
        fn charge(&self) -> f64 {
            0.0
        }
    }
    struct DummyHorloge;
    impl etiage_sondes::Horloge for DummyHorloge {
        fn maintenant(&self) -> u64 {
            1_800_000_000
        }
    }
    struct DummyNotif;
    impl etiage_sondes::Notifieur for DummyNotif {
        fn notifier(&self, _t: &str, _c: &str) {}
    }
}
