use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::PathBuf;

use etiage_coeur::Echantillon;

/// Historique des échantillons : un fichier JSONL par jour UTC, en ajout seul.
/// C'est le seul endroit du projet qui supprime un fichier (sa propre purge).
pub struct Historique {
    dossier: PathBuf,
}

/// Date civile UTC d'un instant (secondes depuis l'époque Unix), via
/// l'algorithme de Howard Hinnant — pas de dépendance de date.
fn date_utc(instant: u64) -> (i64, u32, u32) {
    let jours = (instant / 86_400) as i64;
    let z = jours + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Jour (jours depuis l'époque Unix) d'une date civile.
fn jour_depuis_date(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn nom_fichier_pour(instant: u64) -> String {
    let (y, m, d) = date_utc(instant);
    format!("echantillons-{y:04}-{m:02}-{d:02}.jsonl")
}

/// Reconnaît exactement `echantillons-AAAA-MM-JJ.jsonl` avec une date valide.
fn parser_nom_fichier(nom: &str) -> Option<i64> {
    let corps = nom.strip_prefix("echantillons-")?.strip_suffix(".jsonl")?;
    let mut it = corps.split('-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: u32 = it.next()?.parse().ok()?;
    let d: u32 = it.next()?.parse().ok()?;
    if it.next().is_some() || corps.len() != 10 {
        return None;
    }
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let jour = jour_depuis_date(y, m, d);
    // aller-retour pour rejeter les dates impossibles (30 février, etc.)
    if date_utc((jour as u64) * 86_400) != (y, m, d) {
        return None;
    }
    Some(jour)
}

impl Historique {
    pub fn new(dossier: PathBuf) -> Self {
        Self { dossier }
    }

    /// Ajoute un échantillon (une ligne JSON) au fichier du jour UTC.
    /// Crée le dossier au besoin.
    pub fn ajouter(&self, e: &Echantillon) -> io::Result<()> {
        std::fs::create_dir_all(&self.dossier)?;
        let chemin = self.dossier.join(nom_fichier_pour(e.instant));
        let mut f = OpenOptions::new().create(true).append(true).open(chemin)?;
        let mut ligne =
            serde_json::to_string(e).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        ligne.push('\n');
        f.write_all(ligne.as_bytes())
    }

    /// Relit les échantillons d'instant >= `depuis`, triés par instant.
    /// Une ligne tronquée par un arrêt brutal est ignorée, sans erreur.
    pub fn lire_depuis(&self, depuis: u64) -> Vec<Echantillon> {
        let mut v = Vec::new();
        let Ok(entries) = std::fs::read_dir(&self.dossier) else {
            return v;
        };
        for entry in entries.flatten() {
            let nom = entry.file_name().to_string_lossy().into_owned();
            if parser_nom_fichier(&nom).is_none() {
                continue;
            }
            let Ok(contenu) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            for ligne in contenu.lines() {
                if let Ok(e) = serde_json::from_str::<Echantillon>(ligne)
                    && e.instant >= depuis
                {
                    v.push(e);
                }
            }
        }
        v.sort_by_key(|e| e.instant);
        v
    }

    /// Supprime les fichiers de plus de 30 jours. Ne touche que les fichiers
    /// dont le nom correspond exactement au motif propre à l'historique.
    /// C'est le seul appel de suppression de fichier du projet.
    pub fn purger(&self, maintenant: u64) -> io::Result<u32> {
        let Ok(entries) = std::fs::read_dir(&self.dossier) else {
            return Ok(0);
        };
        let jour_actuel = (maintenant / 86_400) as i64;
        let mut supprimes = 0;
        for entry in entries.flatten() {
            let nom = entry.file_name().to_string_lossy().into_owned();
            let Some(jour) = parser_nom_fichier(&nom) else {
                continue;
            };
            if jour_actuel - jour > 30 {
                std::fs::remove_file(entry.path())?;
                supprimes += 1;
            }
        }
        Ok(supprimes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use etiage_coeur::GIO;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COMPTEUR: AtomicU32 = AtomicU32::new(0);

    fn dossier_test() -> PathBuf {
        let n = COMPTEUR.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("etiage-hist-{}-{}", std::process::id(), n))
    }

    fn ech(instant: u64, libres_gio: u64) -> Echantillon {
        Echantillon {
            instant,
            libres: libres_gio * GIO,
            total: 1_862 * GIO,
            rustc: 0,
        }
    }

    #[test]
    fn ce_qui_est_ecrit_se_relit() {
        let d = dossier_test();
        let h = Historique::new(d.clone());
        h.ajouter(&ech(100, 400)).unwrap();
        h.ajouter(&ech(200, 399)).unwrap();
        h.ajouter(&ech(300, 398)).unwrap();
        let relus = h.lire_depuis(0);
        assert_eq!(relus, vec![ech(100, 400), ech(200, 399), ech(300, 398)]);
        assert_eq!(h.lire_depuis(200), vec![ech(200, 399), ech(300, 398)]);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn une_ligne_tronquee_est_ignoree() {
        let d = dossier_test();
        std::fs::create_dir_all(&d).unwrap();
        let chemin = d.join(nom_fichier_pour(1_700_000_000));
        let mut contenu = serde_json::to_string(&ech(1_700_000_000, 400)).unwrap();
        contenu.push('\n');
        contenu.push_str(&serde_json::to_string(&ech(1_700_000_030, 399)).unwrap());
        contenu.push('\n');
        contenu.push_str("{\"instant\":17"); // arrêt brutal en pleine ligne
        std::fs::write(&chemin, contenu).unwrap();
        let h = Historique::new(d.clone());
        assert_eq!(
            h.lire_depuis(0),
            vec![ech(1_700_000_000, 400), ech(1_700_000_030, 399)]
        );
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn la_purge_ne_touche_que_ses_propres_fichiers() {
        let d = dossier_test();
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("echantillons-2026-01-01.jsonl"), "x").unwrap();
        std::fs::write(d.join("notes.txt"), "x").unwrap();
        std::fs::write(d.join("echantillons-2026-13-99.jsonl"), "x").unwrap();
        std::fs::write(d.join("echantillons-2026-01-01.jsonl.bak"), "x").unwrap();
        let h = Historique::new(d.clone());
        // 2026-11-17 : 2026-01-01 a plus de 30 jours
        let maintenant = 1_800_000_000; // 2027-01-15
        let n = h.purger(maintenant).unwrap();
        assert_eq!(n, 1);
        assert!(!d.join("echantillons-2026-01-01.jsonl").exists());
        assert!(d.join("notes.txt").exists());
        assert!(d.join("echantillons-2026-13-99.jsonl").exists());
        assert!(d.join("echantillons-2026-01-01.jsonl.bak").exists());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn la_purge_garde_trente_jours() {
        let d = dossier_test();
        std::fs::create_dir_all(&d).unwrap();
        let maintenant = 1_800_000_000u64;
        let vieux_29 = d.join(nom_fichier_pour(maintenant - 29 * 86_400));
        let vieux_31 = d.join(nom_fichier_pour(maintenant - 31 * 86_400));
        std::fs::write(&vieux_29, "x").unwrap();
        std::fs::write(&vieux_31, "x").unwrap();
        let h = Historique::new(d.clone());
        assert_eq!(h.purger(maintenant).unwrap(), 1);
        assert!(vieux_29.exists());
        assert!(!vieux_31.exists());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn un_dossier_absent_est_cree_a_l_ecriture() {
        let d = dossier_test();
        let h = Historique::new(d.clone());
        h.ajouter(&ech(1_700_000_000, 400)).unwrap();
        assert_eq!(h.lire_depuis(0), vec![ech(1_700_000_000, 400)]);
        std::fs::remove_dir_all(&d).ok();
    }
}
