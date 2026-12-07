use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use etiage_coeur::Genre;
use std::os::unix::fs::MetadataExt;

/// Un répertoire de build ou un cache trouvé par le parcours.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Trouve {
    pub chemin: PathBuf,
    pub genre: Genre,
    pub projet: Option<PathBuf>,
}

#[derive(Clone, Debug, Default)]
pub struct Parcours {
    pub trouves: Vec<Trouve>,
    pub partiel: bool,
}

/// Répertoires qu'on ne descend jamais.
const IGNORES: [&str; 3] = ["node_modules", ".git", ".jj"];

/// Caches d'outils recherchés dans le domicile, `projet = None`.
const CACHES_OUTILS: [&str; 6] = [
    ".cache/uv",
    ".cargo/registry",
    "Library/Caches/Homebrew",
    ".npm",
    ".bun/install/cache",
    "Library/Developer/Xcode/DerivedData",
];

/// Découvre les répertoires de build sous les racines, plus les caches
/// d'outils du domicile. Lecture seule : aucun lien symbolique suivi,
/// aucun changement de volume.
pub fn parcours_complet(racines: &[PathBuf], domicile: &Path, annuler: &AtomicBool) -> Parcours {
    let mut trouves = Vec::new();
    let mut partiel = false;
    for racine in racines {
        if annuler.load(std::sync::atomic::Ordering::Relaxed) {
            // Un parcours coupé ne doit pas être daté comme complet,
            // ni remplacer les caches déjà connus par une liste tronquée.
            partiel = true;
            return Parcours { trouves, partiel };
        }
        match std::fs::symlink_metadata(racine) {
            Ok(meta) if meta.is_dir() => {
                let dev = meta.dev();
                explorer(racine, dev, &mut trouves, &mut partiel, annuler);
            }
            Ok(_) => partiel = true,  // racine qui n'est pas un répertoire
            Err(_) => partiel = true, // racine absente : disque externe débranché, etc.
        }
    }
    if annuler.load(std::sync::atomic::Ordering::Relaxed) {
        partiel = true;
        return Parcours { trouves, partiel };
    }
    for cache in CACHES_OUTILS {
        let p = domicile.join(cache);
        if std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir()) {
            trouves.push(Trouve {
                chemin: p,
                genre: Genre::CacheOutil,
                projet: None,
            });
        }
    }
    Parcours { trouves, partiel }
}

/// Explore un répertoire et ses descendants, sans suivre les liens.
fn explorer(
    dir: &Path,
    dev_racine: u64,
    trouves: &mut Vec<Trouve>,
    partiel: &mut bool,
    annuler: &AtomicBool,
) {
    if annuler.load(std::sync::atomic::Ordering::Relaxed) {
        *partiel = true;
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        *partiel = true; // répertoire illisible
        return;
    };
    for entry in entries.flatten() {
        if annuler.load(std::sync::atomic::Ordering::Relaxed) {
            *partiel = true;
            return;
        }
        let chemin = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&chemin) else {
            continue; // disparu entre-temps
        };
        if meta.file_type().is_symlink() {
            continue; // jamais de lien symbolique
        }
        if !meta.is_dir() {
            continue;
        }
        if meta.dev() != dev_racine {
            continue; // ne jamais changer de volume
        }
        let nom = entry.file_name();
        let nom = nom.to_string_lossy();
        if IGNORES.contains(&nom.as_ref()) {
            continue;
        }
        if nom == "target" && est_un_target(&chemin) {
            let projet = chemin.parent().map(|p| p.to_path_buf());
            trouves.push(Trouve {
                chemin: chemin.clone(),
                genre: Genre::Target,
                projet: projet.clone(),
            });
            if chercher_incrementals(&chemin, &projet, trouves, annuler) {
                *partiel = true;
                return;
            }
            continue; // on ne descend pas dans un target
        }
        explorer(&chemin, dev_racine, trouves, partiel, annuler);
    }
}

/// Un répertoire `target` est retenu s'il contient `CACHEDIR.TAG` ou si son
/// parent contient `Cargo.toml`.
fn est_un_target(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir.join("CACHEDIR.TAG")).is_ok()
        || dir.parent().is_some_and(|p| p.join("Cargo.toml").exists())
}

/// Cherche les `incremental` d'un target, aux positions reconnues :
/// `{debug,release}/incremental`, `*/{debug,release}/incremental` et
/// `*/*/{debug,release}/incremental`. Plus profond (cas Android), ignoré.
/// Rend `true` si l'annulation a coupé la recherche : l'appelant doit
/// marquer le parcours partiel, sinon un `incremental` manquant passerait
/// pour absent.
fn chercher_incrementals(
    target: &Path,
    projet: &Option<PathBuf>,
    trouves: &mut Vec<Trouve>,
    annuler: &AtomicBool,
) -> bool {
    let mut niveau1 = Vec::new();
    let Ok(entries) = std::fs::read_dir(target) else {
        return false;
    };
    for entry in entries.flatten() {
        if annuler.load(std::sync::atomic::Ordering::Relaxed) {
            return true;
        }
        let chemin = entry.path();
        if std::fs::symlink_metadata(&chemin).is_ok_and(|m| m.is_dir()) {
            niveau1.push(chemin);
        }
    }
    for d1 in &niveau1 {
        if annuler.load(std::sync::atomic::Ordering::Relaxed) {
            return true;
        }
        let nom1 = d1
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if nom1 == "debug" || nom1 == "release" {
            pousse_incremental(&d1.join("incremental"), projet, trouves);
        }
        let Ok(entries2) = std::fs::read_dir(d1) else {
            continue;
        };
        for e2 in entries2.flatten() {
            let d2 = e2.path();
            if !std::fs::symlink_metadata(&d2).is_ok_and(|m| m.is_dir()) {
                continue;
            }
            let nom2 = d2
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if nom2 == "debug" || nom2 == "release" {
                pousse_incremental(&d2.join("incremental"), projet, trouves);
                continue;
            }
            let Ok(entries3) = std::fs::read_dir(&d2) else {
                continue;
            };
            for e3 in entries3.flatten() {
                let d3 = e3.path();
                if !std::fs::symlink_metadata(&d3).is_ok_and(|m| m.is_dir()) {
                    continue;
                }
                let nom3 = d3
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if nom3 == "debug" || nom3 == "release" {
                    pousse_incremental(&d3.join("incremental"), projet, trouves);
                }
            }
        }
    }
    false
}

fn pousse_incremental(chemin: &Path, projet: &Option<PathBuf>, trouves: &mut Vec<Trouve>) {
    if std::fs::symlink_metadata(chemin).is_ok_and(|m| m.is_dir()) {
        trouves.push(Trouve {
            chemin: chemin.to_path_buf(),
            genre: Genre::Incremental,
            projet: projet.clone(),
        });
    }
}

/// Blocs alloués (somme de `st_blocks * 512`, borne haute) et dernière
/// écriture d'un chemin, en excluant les sous-chemins donnés (pour ne pas
/// compter deux fois un `incremental` dans son `target`).
/// `None` si le chemin a disparu ou si le parcours est annulé.
pub fn mesurer(chemin: &Path, exclure: &[PathBuf], annuler: &AtomicBool) -> Option<(u64, u64)> {
    let racine = std::fs::symlink_metadata(chemin).ok()?;
    let mut octets = racine.blocks() * 512;
    let mut mtime_max = racine.mtime().max(0) as u64;
    let exclure: HashSet<&PathBuf> = exclure.iter().collect();
    let mut pile = vec![chemin.to_path_buf()];
    while let Some(dir) = pile.pop() {
        if annuler.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let premier = pile.is_empty() && dir == chemin;
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if premier && e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(_) => continue, // sous-répertoire illisible : on saute, on ne s'arrête pas
        };
        for entry in entries.flatten() {
            if annuler.load(std::sync::atomic::Ordering::Relaxed) {
                return None;
            }
            let p = entry.path();
            if exclure.contains(&p) {
                continue; // exclu du total (ex. : l'incremental d'un target)
            }
            let Ok(meta) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            octets += meta.blocks() * 512;
            mtime_max = mtime_max.max(meta.mtime().max(0) as u64);
            if meta.is_dir() {
                pile.push(p);
            }
        }
    }
    Some((octets, mtime_max))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COMPTEUR: AtomicU32 = AtomicU32::new(0);
    const MIO: u64 = 1 << 20;

    fn tmp() -> PathBuf {
        let n = COMPTEUR.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("etiage-parcours-{}-{}", std::process::id(), n))
    }

    fn ecrire(chemin: &Path, octets: u64) {
        std::fs::create_dir_all(chemin.parent().unwrap()).unwrap();
        std::fs::write(chemin, vec![0u8; octets as usize]).unwrap();
    }

    #[test]
    fn un_target_cargo_et_son_incremental_sont_trouves() {
        let d = tmp();
        let p = d.join("p");
        ecrire(&p.join("Cargo.toml"), 10);
        ecrire(&p.join("target/debug/incremental/x"), 100);
        let annuler = AtomicBool::new(false);
        let r = parcours_complet(std::slice::from_ref(&d), &d, &annuler);
        let target = r.trouves.iter().find(|t| t.genre == Genre::Target).unwrap();
        assert_eq!(target.chemin, p.join("target"));
        assert_eq!(target.projet, Some(p.clone()));
        let inc = r
            .trouves
            .iter()
            .find(|t| t.genre == Genre::Incremental)
            .unwrap();
        assert_eq!(inc.chemin, p.join("target/debug/incremental"));
        assert_eq!(inc.projet, Some(p));
        assert!(!r.partiel);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn un_parcours_annule_est_partiel() {
        let d = tmp();
        let p = d.join("p");
        ecrire(&p.join("Cargo.toml"), 10);
        ecrire(&p.join("target/debug/x"), 100);
        let annuler = AtomicBool::new(true);
        let r = parcours_complet(std::slice::from_ref(&d), &d, &annuler);
        assert!(
            r.partiel,
            "un parcours annulé ne doit pas être pris pour complet"
        );
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn un_incremental_de_build_android_n_est_pas_retenu() {
        let d = tmp();
        let p = d.join("p");
        ecrire(&p.join("Cargo.toml"), 10);
        ecrire(
            &p.join("target/android/app/build/intermediates/incremental/x"),
            100,
        );
        let annuler = AtomicBool::new(false);
        let r = parcours_complet(std::slice::from_ref(&d), &d, &annuler);
        assert!(r.trouves.iter().any(|t| t.genre == Genre::Target));
        assert!(r.trouves.iter().all(|t| t.genre != Genre::Incremental));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn un_dossier_target_sans_cargo_n_est_pas_retenu() {
        let d = tmp();
        ecrire(&d.join("photos/target/debug/x"), 100);
        let annuler = AtomicBool::new(false);
        let r = parcours_complet(std::slice::from_ref(&d), &d, &annuler);
        assert!(r.trouves.is_empty(), "{:?}", r.trouves);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn la_taille_d_un_target_exclut_son_incremental() {
        let d = tmp();
        let p = d.join("p");
        ecrire(&p.join("Cargo.toml"), 10);
        let inc = p.join("target/debug/incremental");
        ecrire(&inc.join("x"), MIO);
        ecrire(&p.join("target/release/y"), 2 * MIO);
        let annuler = AtomicBool::new(false);
        let (avec, _) = mesurer(&p.join("target"), &[], &annuler).unwrap();
        let (sans, _) = mesurer(&p.join("target"), std::slice::from_ref(&inc), &annuler).unwrap();
        assert!(avec >= 3 * MIO, "avec = {avec}");
        assert!((2 * MIO..3 * MIO).contains(&sans), "sans = {sans}");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn une_racine_absente_marque_le_parcours_partiel() {
        let d = tmp();
        let saine = d.join("saine");
        ecrire(&saine.join("p/Cargo.toml"), 10);
        ecrire(&saine.join("p/target/release/x"), 100);
        let annuler = AtomicBool::new(false);
        let r = parcours_complet(&[d.join("nexiste-pas"), saine], &d, &annuler);
        assert!(r.partiel);
        assert_eq!(r.trouves.len(), 1);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn un_lien_symbolique_en_boucle_ne_bloque_pas() {
        let d = tmp();
        std::fs::create_dir_all(d.join("a")).unwrap();
        std::os::unix::fs::symlink(d.join("a"), d.join("a/boucle")).unwrap();
        let annuler = AtomicBool::new(false);
        let r = parcours_complet(std::slice::from_ref(&d), &d, &annuler); // termine sans panique
        assert!(r.trouves.is_empty());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn un_repertoire_illisible_est_saute() {
        let d = tmp();
        let p = d.join("p");
        ecrire(&p.join("Cargo.toml"), 10);
        ecrire(&p.join("target/release/x"), 100);
        let bloque = d.join("bloque");
        std::fs::create_dir_all(&bloque).unwrap();
        std::fs::write(bloque.join("secret"), "x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bloque, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        let annuler = AtomicBool::new(false);
        let r = parcours_complet(std::slice::from_ref(&d), &d, &annuler);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bloque, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(r.partiel);
        assert_eq!(r.trouves.len(), 1);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn l_annulation_arrete_le_parcours() {
        let d = tmp();
        ecrire(&d.join("p/Cargo.toml"), 10);
        ecrire(&d.join("p/target/release/x"), 100);
        let annuler = AtomicBool::new(true);
        let r = parcours_complet(std::slice::from_ref(&d), &d, &annuler);
        assert!(r.trouves.is_empty());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn les_caches_d_outils_sont_cherches_dans_le_domicile() {
        let d = tmp();
        std::fs::create_dir_all(d.join(".cache/uv")).unwrap();
        let annuler = AtomicBool::new(false);
        let r = parcours_complet(&[d.join("rien")], &d, &annuler);
        let c = r
            .trouves
            .iter()
            .find(|t| t.genre == Genre::CacheOutil)
            .unwrap();
        assert_eq!(c.chemin, d.join(".cache/uv"));
        assert_eq!(c.projet, None);
        std::fs::remove_dir_all(&d).ok();
    }
}
