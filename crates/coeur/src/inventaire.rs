use serde::{Deserialize, Serialize};

/// Ce que l'inventaire a trouvé : un répertoire de build ou un cache d'outil.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Genre {
    Incremental,
    Target,
    CacheOutil,
}

/// Un obstacle connu à la suppression d'un élément. étiage ne conclut jamais
/// « purgeable » : il rapporte les obstacles et classe.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Obstacle {
    CompilationEnCours,
    ReferenceParUnService { plist: String },
    NonCommite { fichiers: u32 },
    NonPousse { commits: u32 },
    Verrou,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Famille {
    SansObstacleConnu,
    Obstacle,
    Inconnu,
}

/// État d'un répertoire de travail versionné. `Indetermine` : l'état n'a pas
/// pu être établi, la famille ne pourra pas être `SansObstacleConnu`.
#[derive(Clone, Debug, PartialEq)]
pub enum EtatVcs {
    SansObjet,
    Propre,
    Sale { non_commites: u32, non_pousses: u32 },
    Indetermine,
}

/// Faits établis (en lecture seule) pour un élément trouvé.
pub struct Faits {
    pub compilation_en_cours: bool,
    pub service: Option<String>,
    pub vcs: EtatVcs,
    pub verrou: Option<bool>,
}

/// Classe un élément : tout obstacle établi donne `Obstacle` avec la liste
/// complète ; sinon `Indetermine` donne `Inconnu` ; sinon `SansObstacleConnu`.
pub fn classer(f: &Faits) -> (Famille, Vec<Obstacle>) {
    let mut obstacles = Vec::new();
    if f.compilation_en_cours {
        obstacles.push(Obstacle::CompilationEnCours);
    }
    if let Some(plist) = &f.service {
        obstacles.push(Obstacle::ReferenceParUnService {
            plist: plist.clone(),
        });
    }
    if let EtatVcs::Sale {
        non_commites,
        non_pousses,
    } = f.vcs
    {
        if non_commites > 0 {
            obstacles.push(Obstacle::NonCommite {
                fichiers: non_commites,
            });
        }
        if non_pousses > 0 {
            obstacles.push(Obstacle::NonPousse {
                commits: non_pousses,
            });
        }
    }
    if f.verrou == Some(true) {
        obstacles.push(Obstacle::Verrou);
    }
    if !obstacles.is_empty() {
        (Famille::Obstacle, obstacles)
    } else if f.vcs == EtatVcs::Indetermine {
        (Famille::Inconnu, Vec::new())
    } else {
        (Famille::SansObstacleConnu, Vec::new())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Element {
    pub chemin: String,
    pub genre: Genre,
    pub octets: u64,
    pub derniere_ecriture: u64,
    pub famille: Famille,
    pub obstacles: Vec<Obstacle>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Inventaire {
    pub pris_a: u64,
    pub complet_a: Option<u64>,
    pub partiel: bool,
    /// Triés par octets décroissants.
    pub elements: Vec<Element>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Demandeur {
    Automatique,
    Agent,
    Humain { forcer: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    ParcoursComplet,
    Rafraichissement,
    Rien,
}

/// Décide quoi faire d'une demande d'inventaire. Aucun parcours complet
/// pendant une vague, sauf demande forcée de l'humain ; un agent ne déclenche
/// au plus qu'un rafraîchissement par quart d'heure.
pub fn decider(
    d: Demandeur,
    en_vague: bool,
    age_complet_s: Option<u64>,
    age_mesure_s: Option<u64>,
) -> Action {
    match d {
        Demandeur::Humain { forcer: true } => Action::ParcoursComplet,
        Demandeur::Humain { forcer: false } | Demandeur::Automatique => {
            if !en_vague && age_complet_s.is_none_or(|a| a >= 3_600) {
                Action::ParcoursComplet
            } else if age_mesure_s.is_none_or(|a| a >= 900) {
                Action::Rafraichissement
            } else {
                Action::Rien
            }
        }
        Demandeur::Agent => {
            if age_mesure_s.is_none_or(|a| a >= 900) {
                Action::Rafraichissement
            } else {
                Action::Rien
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn faits(vcs: EtatVcs) -> Faits {
        Faits {
            compilation_en_cours: false,
            service: None,
            vcs,
            verrou: None,
        }
    }

    #[test]
    fn un_etat_vcs_indetermine_n_est_jamais_sans_obstacle() {
        let (famille, obstacles) = classer(&faits(EtatVcs::Indetermine));
        assert_eq!(famille, Famille::Inconnu);
        assert!(obstacles.is_empty());
    }

    #[test]
    fn une_compilation_en_cours_est_un_obstacle() {
        let f = Faits {
            compilation_en_cours: true,
            ..faits(EtatVcs::Propre)
        };
        let (famille, obstacles) = classer(&f);
        assert_eq!(famille, Famille::Obstacle);
        assert_eq!(obstacles, vec![Obstacle::CompilationEnCours]);
    }

    #[test]
    fn tous_les_obstacles_sont_listes() {
        let f = Faits {
            compilation_en_cours: true,
            service: Some("/tmp/s.plist".into()),
            vcs: EtatVcs::Sale {
                non_commites: 2,
                non_pousses: 1,
            },
            verrou: Some(true),
        };
        let (famille, obstacles) = classer(&f);
        assert_eq!(famille, Famille::Obstacle);
        assert_eq!(obstacles.len(), 5);
        assert!(obstacles.contains(&Obstacle::CompilationEnCours));
        assert!(obstacles.contains(&Obstacle::ReferenceParUnService {
            plist: "/tmp/s.plist".into()
        }));
        assert!(obstacles.contains(&Obstacle::NonCommite { fichiers: 2 }));
        assert!(obstacles.contains(&Obstacle::NonPousse { commits: 1 }));
        assert!(obstacles.contains(&Obstacle::Verrou));
    }

    #[test]
    fn un_depot_propre_sans_rien_d_autre_est_sans_obstacle_connu() {
        let (famille, obstacles) = classer(&faits(EtatVcs::Propre));
        assert_eq!(famille, Famille::SansObstacleConnu);
        assert!(obstacles.is_empty());
    }

    #[test]
    fn pas_de_parcours_complet_pendant_une_vague() {
        assert_eq!(
            decider(Demandeur::Automatique, true, None, None),
            Action::Rafraichissement
        );
    }

    #[test]
    fn l_humain_peut_forcer_un_parcours_en_pleine_vague() {
        assert_eq!(
            decider(Demandeur::Humain { forcer: true }, true, Some(60), Some(60)),
            Action::ParcoursComplet
        );
    }

    #[test]
    fn vingt_agents_ne_lancent_qu_une_mesure() {
        assert_eq!(
            decider(Demandeur::Agent, false, None, Some(60)),
            Action::Rien
        );
    }

    #[test]
    fn un_agent_ne_declenche_jamais_de_parcours_complet() {
        assert_eq!(
            decider(Demandeur::Agent, false, None, None),
            Action::Rafraichissement
        );
    }

    #[test]
    fn un_parcours_complet_par_heure_au_plus() {
        assert_ne!(
            decider(Demandeur::Automatique, false, Some(3_599), None),
            Action::ParcoursComplet
        );
        assert_eq!(
            decider(Demandeur::Automatique, false, Some(3_600), None),
            Action::ParcoursComplet
        );
    }
}
