//! Garde-fou du cahier des charges (critère 6) : aucun appel de suppression de
//! fichier n'existe hors de la purge de l'historique propre à étiage.
//!
//! On scanne le code de production de `crates/*/src/**/*.rs` (les modules
//! `#[cfg(test)]` sont exclus : les tests nettoient leurs répertoires temporaires).

use std::path::{Path, PathBuf};

fn fichiers_src(racine: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(racine) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            fichiers_src(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn aucun_appel_de_suppression_hors_de_l_historique() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let crates = workspace.join("crates");
    let mut fichiers = Vec::new();
    for entry in std::fs::read_dir(&crates).unwrap().flatten() {
        let src = entry.path().join("src");
        if src.is_dir() {
            fichiers_src(&src, &mut fichiers);
        }
    }
    assert!(!fichiers.is_empty());
    let historique = workspace.join("crates/sondes/src/historique.rs");
    let motifs = ["remove_file", "remove_dir", "unlink", "rmdir", "\"rm\""];
    for f in fichiers {
        let contenu = std::fs::read_to_string(&f).unwrap();
        // on ne scanne que le code de production (avant le premier #[cfg(test)])
        let prod = match contenu.find("#[cfg(test)]") {
            Some(i) => &contenu[..i],
            None => &contenu[..],
        };
        for motif in motifs {
            if prod.contains(motif) && f != historique {
                panic!(
                    "{} contient « {} » hors de historique.rs",
                    f.display(),
                    motif
                );
            }
        }
    }
    // l'historique contient bien la purge (seul endroit autorisé)
    let hist = std::fs::read_to_string(&historique).unwrap();
    assert!(hist.contains("remove_file"));
}
