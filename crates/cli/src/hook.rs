//! `etiage hook claude-code` : sortie pour un hook de harnais (SessionStart et
//! UserPromptSubmit de Claude Code). Lit le JSON du harnais sur stdin,
//! interroge le démon, n'écrit que s'il y a quelque chose à dire.
//!
//! Un hook ne doit ni bloquer ni faire échouer une session : code 0 toujours,
//! jamais de stderr, délai maximal de 500 ms côté démon.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

use etiage_coeur::{Element, Etat, GIO, Niveau, formater_duree, formater_nombre, nom_poste};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::commandes::{analyser_etat, demander};

/// Mémoire des sessions : `sessions.json` dans le dossier de données, table
/// `session_id -> { niveau, vu_a }`, réécrite en entier à chaque changement.
/// Les entrées de plus de 7 jours sont omises à la réécriture. Aucun fichier
/// n'est supprimé.
#[derive(Serialize, Deserialize, Default)]
pub struct Sessions {
    pub sessions: HashMap<String, SessionVu>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct SessionVu {
    pub niveau: Niveau,
    pub vu_a: u64,
}

pub fn charger_sessions(dossier: &Path) -> Sessions {
    std::fs::read_to_string(dossier.join("sessions.json"))
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
        .unwrap_or_default()
}

pub fn sauvegarder_sessions(dossier: &Path, sessions: &Sessions, maintenant: u64) {
    let mut sessions = Sessions {
        sessions: sessions.sessions.clone(),
    };
    sessions
        .sessions
        .retain(|_, s| maintenant.saturating_sub(s.vu_a) <= 7 * 86_400);
    if let Ok(json) = serde_json::to_string(&sessions) {
        let _ = std::fs::write(dossier.join("sessions.json"), json);
    }
}

/// Faut-il parler à cette session ? Oui si le niveau courant diffère du
/// dernier niveau dit à cette session ; une session jamais vue est réputée
/// avoir entendu `ok`.
pub fn doit_parler(sessions: &Sessions, session_id: &str, niveau: Niveau) -> bool {
    sessions
        .sessions
        .get(session_id)
        .map(|s| s.niveau != niveau)
        .unwrap_or(niveau != Niveau::Ok)
}

/// Niveau en anglais, pour le texte du hook (lu par le modèle de l'agent).
fn niveau_anglais(n: Niveau) -> &'static str {
    match n {
        Niveau::Ok => "OK",
        Niveau::Attention => "WARNING",
        Niveau::Alerte => "ALERT",
        Niveau::Critique => "CRITICAL",
    }
}

/// Texte pour un niveau au moins `attention` (sortie du hook, en anglais).
pub fn texte_alerte(etat: &Etat, plus_gros: &[Element]) -> String {
    let mut s = format!(
        "[etiage] Disk {}: {} GiB free of {}",
        niveau_anglais(etat.niveau),
        formater_nombre(etat.libres / GIO),
        formater_nombre(etat.total / GIO),
    );
    if let Some(r) = etat.restant_s {
        s += &format!(", about {} until full.", formater_duree(r));
    } else {
        s.push('.');
    }
    if !plus_gros.is_empty() {
        let postes: Vec<String> = plus_gros
            .iter()
            .map(|e| {
                format!(
                    "{} ({} GiB)",
                    nom_poste(&e.chemin),
                    formater_nombre(e.octets / GIO)
                )
            })
            .collect();
        s += &format!("\nLargest recoverable items: {}", postes.join(", "));
    }
    s += "\nBefore deleting anything, call the MCP tool disk_recoverable: it reports
known obstacles (build in progress, service, unpushed work).
etiage deletes nothing and does not authorize deleting anything.";
    s
}

/// Texte au retour à la normale.
pub fn texte_normal(etat: &Etat) -> String {
    format!(
        "[etiage] Disk back to normal: {} GiB free.",
        etat.libres / GIO
    )
}

/// Cœur du hook, pur : given l'entrée du harnais et la réponse `etat` du
/// démon, rend le texte à afficher (vide si rien à dire) et met à jour la
/// mémoire des sessions.
pub fn traiter(
    entree: &str,
    rep: Option<&str>,
    sessions: &mut Sessions,
    maintenant: u64,
) -> String {
    let Ok(v) = serde_json::from_str::<Value>(entree) else {
        return String::new(); // entrée illisible : on se tait
    };
    let Some(session_id) = v
        .get("session_id")
        .and_then(|s| s.as_str())
        .map(str::to_string)
    else {
        return String::new();
    };
    let Some(rep) = rep else {
        return String::new(); // démon injoignable : on se tait
    };
    let Some((etat, plus_gros)) = analyser_etat(rep) else {
        return String::new();
    };
    let Some(etat) = etat else {
        return String::new();
    };
    if !doit_parler(sessions, &session_id, etat.niveau) {
        return String::new();
    }
    let texte = if etat.niveau >= Niveau::Attention {
        texte_alerte(&etat, &plus_gros)
    } else {
        texte_normal(&etat)
    };
    sessions.sessions.insert(
        session_id,
        SessionVu {
            niveau: etat.niveau,
            vu_a: maintenant,
        },
    );
    texte
}

/// Lit stdin, interroge le démon (500 ms max), écrit le texte s'il y a lieu.
/// Ne rend jamais d'erreur : code 0 garanti par l'appelant.
pub async fn lancer_hook_claude_code(port: u16, dossier: &Path, maintenant: u64) -> String {
    let mut entree = String::new();
    let _ = std::io::stdin().read_to_string(&mut entree);
    let requete = json!({"command": "state"});
    let rep = match tokio::time::timeout(Duration::from_millis(500), demander(port, &requete)).await
    {
        Ok(Ok(rep)) => Some(rep),
        _ => None,
    };
    let mut sessions = charger_sessions(dossier);
    let texte = traiter(&entree, rep.as_deref(), &mut sessions, maintenant);
    if !texte.is_empty() {
        sauvegarder_sessions(dossier, &sessions, maintenant);
    }
    texte
}

#[cfg(test)]
mod tests {
    use super::*;
    use etiage_coeur::GIO;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COMPTEUR: AtomicU32 = AtomicU32::new(0);

    fn tmp() -> PathBuf {
        let n = COMPTEUR.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("etiage-hook-{}-{}", std::process::id(), n))
    }

    fn entree(session: &str) -> String {
        json!({"session_id": session, "hook_event_name": "SessionStart"}).to_string()
    }

    fn reponse(niveau: &str, libres_gio: u64) -> String {
        format!(
            "{{\"state\": {{\"niveau\": \"{niveau}\", \"depuis\": 0, \"libres\": {}, \"total\": {}, \"debit_court\": null, \"debit_long\": null, \"restant_s\": null, \"en_vague\": false, \"rustc\": 0}}, \"top_items\": []}}",
            libres_gio * GIO,
            1_862 * GIO
        )
    }

    #[test]
    fn une_session_neuve_sur_disque_sain_n_entend_rien() {
        let mut s = Sessions::default();
        assert_eq!(
            traiter(&entree("s1"), Some(&reponse("ok", 400)), &mut s, 1000),
            ""
        );
    }

    #[test]
    fn une_session_neuve_en_alerte_est_prevenue() {
        let mut s = Sessions::default();
        let t = traiter(&entree("s1"), Some(&reponse("alerte", 148)), &mut s, 1000);
        assert!(t.contains("ALERT"), "{t}");
        assert!(t.contains("148 GiB free of 1 862"), "{t}");
    }

    #[test]
    fn le_texte_alerte_groupe_le_total_et_nomme_les_postes_par_deux_composants() {
        let etat = Etat {
            niveau: Niveau::Alerte,
            depuis: 0,
            libres: 148 * GIO,
            total: 1_862 * GIO,
            debit_court: None,
            debit_long: None,
            restant_s: Some(7_800),
            en_vague: false,
            rustc: 0,
        };
        let plus_gros = vec![Element {
            chemin: "/Users/quentin/work/clever-ai-code-gen/integration".into(),
            genre: etiage_coeur::Genre::Target,
            octets: 101 * GIO,
            derniere_ecriture: 0,
            famille: etiage_coeur::Famille::SansObstacleConnu,
            obstacles: vec![],
        }];
        let t = texte_alerte(&etat, &plus_gros);
        assert!(t.contains("148 GiB free of 1 862"), "{t}");
        assert!(t.contains("about 2 h 10 until full"), "{t}");
        assert!(
            t.contains("clever-ai-code-gen/integration (101 GiB)"),
            "{t}"
        );
        assert!(!t.contains("/Users/quentin"), "{t}");
    }

    #[test]
    fn le_hook_ne_se_repete_pas() {
        let mut s = Sessions::default();
        let r = reponse("alerte", 148);
        assert!(!traiter(&entree("s1"), Some(&r), &mut s, 1000).is_empty());
        assert_eq!(traiter(&entree("s1"), Some(&r), &mut s, 1030), "");
    }

    #[test]
    fn un_changement_de_niveau_est_dit_une_fois() {
        let mut s = Sessions::default();
        assert!(!traiter(&entree("s1"), Some(&reponse("alerte", 148)), &mut s, 1000).is_empty());
        let t = traiter(&entree("s1"), Some(&reponse("critique", 40)), &mut s, 1030);
        assert!(t.contains("CRITICAL"), "{t}");
        assert_eq!(
            traiter(&entree("s1"), Some(&reponse("critique", 40)), &mut s, 1060),
            ""
        );
    }

    #[test]
    fn le_retour_a_la_normale_est_dit() {
        let mut s = Sessions::default();
        traiter(&entree("s1"), Some(&reponse("alerte", 148)), &mut s, 1000);
        let t = traiter(&entree("s1"), Some(&reponse("ok", 412)), &mut s, 2000);
        assert!(t.contains("back to normal"), "{t}");
        assert!(t.contains("412 GiB free"), "{t}");
    }

    #[test]
    fn deux_sessions_sont_independantes() {
        let mut s = Sessions::default();
        let r = reponse("alerte", 148);
        assert!(!traiter(&entree("A"), Some(&r), &mut s, 1000).is_empty());
        assert!(!traiter(&entree("B"), Some(&r), &mut s, 1001).is_empty());
    }

    #[test]
    fn une_entree_illisible_ne_fait_pas_echouer() {
        let mut s = Sessions::default();
        assert_eq!(
            traiter("pas du json", Some(&reponse("alerte", 148)), &mut s, 1000),
            ""
        );
        assert_eq!(traiter("pas du json", None, &mut s, 1000), "");
    }

    #[test]
    fn sans_reponse_du_demon_le_hook_se_tait() {
        let mut s = Sessions::default();
        assert_eq!(traiter(&entree("s1"), None, &mut s, 1000), "");
    }

    #[tokio::test]
    async fn sans_demon_le_hook_se_tait_et_sort_zero() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let p = l.local_addr().unwrap().port();
            drop(l);
            p
        };
        let d = tmp();
        std::fs::create_dir_all(&d).unwrap();
        // stdin simulé : lancer_hook lit stdin ; on teste la partie réseau à part
        let rep = match tokio::time::timeout(
            Duration::from_millis(500),
            demander(port, &json!({"command": "state"})),
        )
        .await
        {
            Ok(Ok(rep)) => Some(rep),
            _ => None,
        };
        let mut s = charger_sessions(&d);
        let t = traiter(&entree("s1"), rep.as_deref(), &mut s, 1000);
        assert_eq!(t, "");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn la_memoire_se_reecrit_et_garde_sept_jours() {
        let d = tmp();
        std::fs::create_dir_all(&d).unwrap();
        let maintenant = 10_000_000u64;
        let mut s = Sessions::default();
        s.sessions.insert(
            "vieille".into(),
            SessionVu {
                niveau: Niveau::Alerte,
                vu_a: maintenant - 8 * 86_400,
            },
        );
        s.sessions.insert(
            "recente".into(),
            SessionVu {
                niveau: Niveau::Alerte,
                vu_a: maintenant - 6 * 86_400,
            },
        );
        sauvegarder_sessions(&d, &s, maintenant);
        let relu = charger_sessions(&d);
        assert!(!relu.sessions.contains_key("vieille"));
        assert!(relu.sessions.contains_key("recente"));
        assert!(d.join("sessions.json").exists());
        std::fs::remove_dir_all(&d).ok();
    }
}
