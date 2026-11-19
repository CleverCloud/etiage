//! Commandes de la CLI : interroge le démon sur 127.0.0.1:port_cli, une ligne
//! JSON dans chaque sens.

use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use etiage_coeur::{
    Echantillon, Element, Etat, GIO, Niveau, Obstacle, formater_duree, parser_duree,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// Dossier de données du démon.
pub fn dossier_donnees() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"));
    home.join("Library/Application Support/etiage")
}

/// Envoie une requête au démon, rend la ligne de réponse.
pub async fn demander(port: u16, requete: &Value) -> io::Result<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    stream
        .write_all(format!("{}\n", serde_json::to_string(requete)?).as_bytes())
        .await?;
    let mut lignes = BufReader::new(stream).lines();
    match lignes.next_line().await? {
        Some(ligne) => Ok(ligne),
        None => Err(io::Error::new(io::ErrorKind::UnexpectedEof, "réponse vide")),
    }
}

/// Code de sortie de `status` : 0 ok, 1 attention, 2 alerte, 3 critique,
/// 4 démon injoignable.
pub fn code_pour_niveau(niveau: Option<Niveau>) -> u8 {
    match niveau {
        Some(Niveau::Ok) => 0,
        Some(Niveau::Attention) => 1,
        Some(Niveau::Alerte) => 2,
        Some(Niveau::Critique) => 3,
        None => 4,
    }
}

/// Nombre groupé par trois avec une espace : 1862 → « 1 862 ».
pub fn nombre(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// Ligne de `status` :
/// `alerte — 148 Gio libres sur 1 862 (92 %), environ 2 h 10 avant saturation, vague en cours (30 rustc)`.
pub fn ligne_status(etat: Option<&Etat>) -> String {
    let Some(etat) = etat else {
        return "ok — aucune mesure pour l'instant".into();
    };
    let mut s = format!(
        "{} — {} Gio libres sur {} ({} %)",
        etat.niveau.nom(),
        nombre(etat.libres / GIO),
        nombre(etat.total / GIO),
        (etat.libres * 100).checked_div(etat.total).unwrap_or(0),
    );
    if let Some(r) = etat.restant_s {
        s += &format!(", environ {} avant saturation", formater_duree(r));
    }
    if etat.en_vague {
        s += &format!(", vague en cours ({} rustc)", etat.rustc);
    }
    s
}

/// Ligne de `inventaire` : taille, âge, famille, obstacles, chemin.
pub fn ligne_inventaire(el: &Element, maintenant: u64) -> String {
    let age = maintenant.saturating_sub(el.derniere_ecriture);
    let obstacles: Vec<String> = el.obstacles.iter().map(texte_obstacle).collect();
    format!(
        "{} Gio, il y a {}, {}, {}, {}",
        nombre(el.octets / GIO),
        formater_duree(age),
        texte_famille(el.famille),
        if obstacles.is_empty() {
            "aucun obstacle".to_string()
        } else {
            obstacles.join(" ; ")
        },
        el.chemin,
    )
}

fn texte_famille(f: etiage_coeur::Famille) -> &'static str {
    match f {
        etiage_coeur::Famille::SansObstacleConnu => "sans_obstacle_connu",
        etiage_coeur::Famille::Obstacle => "obstacle",
        etiage_coeur::Famille::Inconnu => "inconnu",
    }
}

fn texte_obstacle(o: &Obstacle) -> String {
    match o {
        Obstacle::CompilationEnCours => "compilation en cours".into(),
        Obstacle::ReferenceParUnService { plist } => format!("référencé par le service {plist}"),
        Obstacle::NonCommite { fichiers } => format!("{fichiers} fichiers non commités"),
        Obstacle::NonPousse { commits } => format!("{commits} commits non poussés"),
        Obstacle::Verrou => "verrou tenu".into(),
    }
}

/// Analyse la réponse `etat` du protocole.
pub fn analyser_etat(rep: &str) -> Option<(Option<Etat>, Vec<Element>)> {
    let v: Value = serde_json::from_str(rep).ok()?;
    let etat = v.get("etat").and_then(|e| {
        if e.is_null() {
            None
        } else {
            serde_json::from_value(e.clone()).ok()
        }
    });
    let plus_gros = v
        .get("plus_gros")
        .and_then(|p| serde_json::from_value(p.clone()).ok())
        .unwrap_or_default();
    Some((etat, plus_gros))
}

pub async fn status(port: u16, json_: bool) -> ExitCode {
    match demander(port, &json!({"commande": "etat"})).await {
        Ok(rep) => {
            let (etat, _) = analyser_etat(&rep).unwrap_or((None, vec![]));
            if json_ {
                let v: Value = serde_json::from_str(&rep).unwrap_or(Value::Null);
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or(rep));
            } else {
                println!("{}", ligne_status(etat.as_ref()));
            }
            ExitCode::from(code_pour_niveau(etat.map(|e| e.niveau)))
        }
        Err(_) => {
            eprintln!("etiage : le démon ne répond pas sur le port {port}");
            ExitCode::from(4)
        }
    }
}

pub async fn inventaire(port: u16, forcer: bool, json_: bool, maintenant: u64) -> ExitCode {
    match demander(port, &json!({"commande": "inventaire", "forcer": forcer})).await {
        Ok(rep) => {
            if json_ {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &serde_json::from_str::<Value>(&rep).unwrap_or(Value::Null)
                    )
                    .unwrap_or(rep)
                );
            } else {
                let v: Value = serde_json::from_str(&rep).unwrap_or(Value::Null);
                let inv: etiage_coeur::Inventaire =
                    serde_json::from_value(v.get("inventaire").cloned().unwrap_or(Value::Null))
                        .unwrap_or_default();
                for el in &inv.elements {
                    println!("{}", ligne_inventaire(el, maintenant));
                }
                if inv.partiel {
                    eprintln!("etiage : inventaire partiel (dernier parcours incomplet)");
                }
            }
            ExitCode::from(0)
        }
        Err(_) => {
            eprintln!("etiage : le démon ne répond pas sur le port {port}");
            ExitCode::from(4)
        }
    }
}

pub async fn historique(port: u16, depuis: Option<&str>, json_: bool, maintenant: u64) -> ExitCode {
    let duree = match depuis {
        Some(s) => match parser_duree(s) {
            Some(d) => d,
            None => {
                eprintln!("etiage : durée illisible « {s} » (ex. 30min, 4h, 2j)");
                return ExitCode::from(2);
            }
        },
        None => 24 * 3_600,
    };
    let depuis_s = maintenant.saturating_sub(duree);
    match demander(
        port,
        &json!({"commande": "historique", "depuis_s": depuis_s}),
    )
    .await
    {
        Ok(rep) => {
            if json_ {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &serde_json::from_str::<Value>(&rep).unwrap_or(Value::Null)
                    )
                    .unwrap_or(rep)
                );
            } else {
                let v: Value = serde_json::from_str(&rep).unwrap_or(Value::Null);
                let echantillons: Vec<Echantillon> =
                    serde_json::from_value(v.get("echantillons").cloned().unwrap_or(Value::Null))
                        .unwrap_or_default();
                for e in &echantillons {
                    println!("{}  {} Gio  rustc={}", e.instant, e.libres / GIO, e.rustc);
                }
            }
            ExitCode::from(0)
        }
        Err(_) => {
            eprintln!("etiage : le démon ne répond pas sur le port {port}");
            ExitCode::from(4)
        }
    }
}

pub async fn acquitter(port: u16, pendant: &str, maintenant: u64) -> ExitCode {
    let Some(duree) = parser_duree(pendant) else {
        eprintln!("etiage : durée illisible « {pendant} » (ex. 30min, 4h, 2j)");
        return ExitCode::from(2);
    };
    match demander(port, &json!({"commande": "acquitter", "pendant_s": duree})).await {
        Ok(rep) => {
            let v: Value = serde_json::from_str(&rep).unwrap_or(Value::Null);
            let jusqu_a = v
                .get("jusqu_a")
                .and_then(|j| j.as_u64())
                .unwrap_or(maintenant + duree);
            println!("rappels acquittés jusqu'à {jusqu_a}");
            ExitCode::from(0)
        }
        Err(_) => {
            eprintln!("etiage : le démon ne répond pas sur le port {port}");
            ExitCode::from(4)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use etiage_coeur::{EtatVcs, Famille, Genre, Inventaire};
    use std::sync::Arc;
    use tokio::net::TcpListener;

    /// Petit serveur double : répond une ligne JSON figée à chaque connexion.
    async fn serveur_double(reponse: String) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let rep = reponse.clone();
                tokio::spawn(async move {
                    let (r, mut w) = stream.into_split();
                    let mut lignes = BufReader::new(r).lines();
                    let _ = lignes.next_line().await;
                    let _ = w.write_all(format!("{rep}\n").as_bytes()).await;
                });
            }
        });
        port
    }

    fn etat_json(niveau: &str, libres_gio: u64) -> String {
        format!(
            "{{\"etat\": {{\"niveau\": \"{niveau}\", \"depuis\": 0, \"libres\": {}, \"total\": {}, \"debit_court\": null, \"debit_long\": null, \"restant_s\": null, \"en_vague\": false, \"rustc\": 0}}, \"plus_gros\": []}}",
            libres_gio * GIO,
            1_862 * GIO
        )
    }

    #[tokio::test]
    async fn status_sort_avec_le_code_du_niveau() {
        let port = serveur_double(etat_json("alerte", 148)).await;
        assert_eq!(status(port, false).await, ExitCode::from(2));
        let port = serveur_double(etat_json("critique", 40)).await;
        assert_eq!(status(port, false).await, ExitCode::from(3));
        let port = serveur_double(etat_json("ok", 400)).await;
        assert_eq!(status(port, false).await, ExitCode::from(0));
    }

    #[tokio::test]
    async fn status_sans_demon_sort_4() {
        // port fermé : on bind puis on jette le listener pour avoir un port libre mais fermé
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let p = l.local_addr().unwrap().port();
            drop(l);
            p
        };
        assert_eq!(status(port, false).await, ExitCode::from(4));
    }

    #[tokio::test]
    async fn status_json_se_deserialise_avec_niveau() {
        let port = serveur_double(etat_json("attention", 290)).await;
        let rep = demander(port, &json!({"commande": "etat"})).await.unwrap();
        let (etat, plus_gros) = analyser_etat(&rep).unwrap();
        assert_eq!(etat.unwrap().niveau, Niveau::Attention);
        assert!(plus_gros.is_empty());
    }

    #[test]
    fn les_durees_se_lisent_en_francais() {
        assert_eq!(formater_duree(7_800), "2 h 10");
        assert_eq!(formater_duree(2_700), "45 min");
        assert_eq!(formater_duree(273_600), "3 j 4 h");
    }

    #[test]
    fn les_durees_en_argument_sont_comprises() {
        assert_eq!(parser_duree("4h"), Some(14_400));
        assert_eq!(parser_duree("30min"), Some(1_800));
        assert_eq!(parser_duree("2j"), Some(172_800));
        assert_eq!(parser_duree("bof"), None);
    }

    #[test]
    fn la_ligne_status_contient_niveau_libres_et_vague() {
        let etat = Etat {
            niveau: Niveau::Alerte,
            depuis: 0,
            libres: 148 * GIO,
            total: 1_862 * GIO,
            debit_court: Some(1.0),
            debit_long: None,
            restant_s: Some(7_800),
            en_vague: true,
            rustc: 30,
        };
        let ligne = ligne_status(Some(&etat));
        assert!(ligne.contains("alerte"), "{ligne}");
        assert!(ligne.contains("148 Gio libres sur 1 862"), "{ligne}");
        assert!(ligne.contains("environ 2 h 10 avant saturation"), "{ligne}");
        assert!(ligne.contains("vague en cours (30 rustc)"), "{ligne}");
    }

    #[test]
    fn l_inventaire_affiche_la_raison_de_l_obstacle() {
        let el = Element {
            chemin: "/x/p/target".into(),
            genre: Genre::Target,
            octets: 101 * GIO,
            derniere_ecriture: 1_000,
            famille: Famille::Obstacle,
            obstacles: vec![Obstacle::CompilationEnCours],
        };
        let ligne = ligne_inventaire(&el, 1_000 + 2_700);
        assert!(ligne.contains("compilation"), "{ligne}");
        assert!(ligne.contains("101 Gio"), "{ligne}");
        assert!(ligne.contains("/x/p/target"), "{ligne}");
        let _ = Arc::new(Inventaire::default());
        let _ = EtatVcs::Propre;
    }
}
