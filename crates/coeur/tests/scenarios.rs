//! Scénarios rejoués : chaque épisode mesuré du cahier des charges devient
//! une suite d'échantillons interpolée à 30 s, rejouée par le moteur.

use std::path::PathBuf;

use etiage_coeur::{Echantillon, Evenement, GIO, Moteur, Niveau, Seuils};

fn donnees(nom: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../donnees")
        .join(nom)
}

/// Lit un CSV `secondes,gio_libres,rustc`, interpole linéairement à un pas
/// de 30 s (`rustc` garde la valeur du point précédent), rejoue le moteur.
fn rejouer(chemin: &PathBuf) -> Vec<(u64, Evenement)> {
    let contenu = std::fs::read_to_string(chemin).unwrap();
    let mut lignes = contenu.lines();
    assert_eq!(lignes.next().unwrap(), "secondes,gio_libres,rustc");
    let points: Vec<(u64, f64, u32)> = lignes
        .map(|l| {
            let mut it = l.split(',');
            (
                it.next().unwrap().parse().unwrap(),
                it.next().unwrap().parse().unwrap(),
                it.next().unwrap().parse().unwrap(),
            )
        })
        .collect();

    let mut echantillons = Vec::new();
    for (i, &(t0, g0, r0)) in points.iter().enumerate() {
        match points.get(i + 1) {
            Some(&(t1, g1, _)) => {
                let mut t = t0;
                while t < t1 {
                    let g = g0 + (g1 - g0) * (t - t0) as f64 / (t1 - t0) as f64;
                    echantillons.push(Echantillon {
                        instant: t,
                        libres: (g * GIO as f64) as u64,
                        total: 1_862 * GIO,
                        rustc: r0,
                    });
                    t += 30;
                }
            }
            None => echantillons.push(Echantillon {
                instant: t0,
                libres: (g0 * GIO as f64) as u64,
                total: 1_862 * GIO,
                rustc: r0,
            }),
        }
    }

    let mut moteur = Moteur::new(Seuils::default());
    let mut evenements = Vec::new();
    for e in echantillons {
        for ev in moteur.avancer(e) {
            evenements.push((e.instant, ev));
        }
    }
    evenements
}

#[test]
fn la_vague_du_12_novembre_passe_en_alerte_en_moins_de_cinq_minutes() {
    let evenements = rejouer(&donnees("2026-11-12-vague.csv"));
    let (t, _) = evenements
        .iter()
        .find(|(_, e)| {
            matches!(
                e,
                Evenement::Montee {
                    vers: Niveau::Alerte,
                    ..
                }
            )
        })
        .expect("une montée vers Alerte est attendue");
    assert!(
        *t <= 300,
        "montée vers Alerte à t={t}, attendue avant 300 s"
    );
}

#[test]
fn la_vague_du_12_novembre_n_atteint_pas_critique() {
    let evenements = rejouer(&donnees("2026-11-12-vague.csv"));
    assert!(
        evenements.iter().all(|(_, e)| !matches!(
            e,
            Evenement::Montee {
                vers: Niveau::Critique,
                ..
            }
        )),
        "{evenements:?}"
    );
}

#[test]
fn un_disque_stable_a_400_gio_ne_dit_rien_en_24_heures() {
    let evenements = rejouer(&donnees("stable-400.csv"));
    assert!(evenements.is_empty(), "{evenements:?}");
}
