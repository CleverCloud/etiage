use serde::{Deserialize, Serialize};

/// What the inventory found: a build directory or a tool cache.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    Incremental,
    Target,
    #[serde(rename = "CacheOutil")]
    ToolCache,
}

/// A known obstacle to removing an item. etiage never concludes
/// "purgeable": it reports the obstacles and classifies.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Obstacle {
    #[serde(rename = "CompilationEnCours")]
    BuildInProgress,
    #[serde(rename = "ReferenceParUnService")]
    ReferencedByService { plist: String },
    #[serde(rename = "NonCommite")]
    Uncommitted {
        #[serde(rename = "fichiers")]
        files: u32,
    },
    #[serde(rename = "NonPousse")]
    Unpushed { commits: u32 },
    #[serde(rename = "Verrou")]
    Lock,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Family {
    #[serde(rename = "SansObstacleConnu")]
    NoKnownObstacle,
    Obstacle,
    #[serde(rename = "Inconnu")]
    Unknown,
}

/// State of a versioned working directory. `Unknown`: the state could not
/// be established, so the family cannot be `NoKnownObstacle`.
#[derive(Clone, Debug, PartialEq)]
pub enum VcsState {
    NotApplicable,
    Clean,
    Dirty { uncommitted: u32, unpushed: u32 },
    Unknown,
}

/// Facts established (read-only) for one found item.
pub struct Facts {
    pub build_in_progress: bool,
    pub service: Option<String>,
    pub vcs: VcsState,
    pub lock: Option<bool>,
}

/// Classifies an item: any established obstacle yields `Obstacle` with the
/// full list; otherwise `VcsState::Unknown` yields `Family::Unknown`;
/// otherwise `NoKnownObstacle`.
pub fn classify(facts: &Facts) -> (Family, Vec<Obstacle>) {
    let mut obstacles = Vec::new();
    if facts.build_in_progress {
        obstacles.push(Obstacle::BuildInProgress);
    }
    if let Some(plist) = &facts.service {
        obstacles.push(Obstacle::ReferencedByService {
            plist: plist.clone(),
        });
    }
    if let VcsState::Dirty {
        uncommitted,
        unpushed,
    } = facts.vcs
    {
        if uncommitted > 0 {
            obstacles.push(Obstacle::Uncommitted { files: uncommitted });
        }
        if unpushed > 0 {
            obstacles.push(Obstacle::Unpushed { commits: unpushed });
        }
    }
    if facts.lock == Some(true) {
        obstacles.push(Obstacle::Lock);
    }
    if !obstacles.is_empty() {
        (Family::Obstacle, obstacles)
    } else if facts.vcs == VcsState::Unknown {
        (Family::Unknown, Vec::new())
    } else {
        (Family::NoKnownObstacle, Vec::new())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Element {
    #[serde(rename = "chemin")]
    pub path: String,
    #[serde(rename = "genre")]
    pub kind: Kind,
    #[serde(rename = "octets")]
    pub bytes: u64,
    #[serde(rename = "derniere_ecriture")]
    pub last_write: u64,
    #[serde(rename = "famille")]
    pub family: Family,
    pub obstacles: Vec<Obstacle>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Inventory {
    #[serde(rename = "pris_a")]
    pub taken_at: u64,
    #[serde(rename = "complet_a")]
    pub completed_at: Option<u64>,
    #[serde(rename = "partiel")]
    pub partial: bool,
    /// Sorted by bytes, descending.
    pub elements: Vec<Element>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Requester {
    Automatic,
    Agent,
    Human { force: bool },
}

/// Wire values stay `parcours_complet`, `rafraichissement`, and `rien`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Action {
    #[serde(rename = "parcours_complet")]
    FullScan,
    #[serde(rename = "rafraichissement")]
    Refresh,
    #[serde(rename = "rien")]
    Nothing,
}

/// Decides what to do with an inventory request. No full scan during a
/// wave, unless a human forces it. An agent triggers at most one refresh
/// per quarter hour.
pub fn decide(
    requester: Requester,
    in_wave: bool,
    full_age_s: Option<u64>,
    measure_age_s: Option<u64>,
) -> Action {
    match requester {
        Requester::Human { force: true } => Action::FullScan,
        Requester::Human { force: false } | Requester::Automatic => {
            if !in_wave && full_age_s.is_none_or(|age| age >= 3_600) {
                Action::FullScan
            } else if measure_age_s.is_none_or(|age| age >= 900) {
                Action::Refresh
            } else {
                Action::Nothing
            }
        }
        Requester::Agent => {
            if measure_age_s.is_none_or(|age| age >= 900) {
                Action::Refresh
            } else {
                Action::Nothing
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(vcs: VcsState) -> Facts {
        Facts {
            build_in_progress: false,
            service: None,
            vcs,
            lock: None,
        }
    }

    #[test]
    fn an_unknown_vcs_state_is_never_free_of_obstacles() {
        let (family, obstacles) = classify(&facts(VcsState::Unknown));
        assert_eq!(family, Family::Unknown);
        assert!(obstacles.is_empty());
    }

    #[test]
    fn a_build_in_progress_is_an_obstacle() {
        let facts = Facts {
            build_in_progress: true,
            ..facts(VcsState::Clean)
        };
        let (family, obstacles) = classify(&facts);
        assert_eq!(family, Family::Obstacle);
        assert_eq!(obstacles, vec![Obstacle::BuildInProgress]);
    }

    #[test]
    fn every_obstacle_is_listed() {
        let facts = Facts {
            build_in_progress: true,
            service: Some("/tmp/s.plist".into()),
            vcs: VcsState::Dirty {
                uncommitted: 2,
                unpushed: 1,
            },
            lock: Some(true),
        };
        let (family, obstacles) = classify(&facts);
        assert_eq!(family, Family::Obstacle);
        assert_eq!(obstacles.len(), 5);
        assert!(obstacles.contains(&Obstacle::BuildInProgress));
        assert!(obstacles.contains(&Obstacle::ReferencedByService {
            plist: "/tmp/s.plist".into()
        }));
        assert!(obstacles.contains(&Obstacle::Uncommitted { files: 2 }));
        assert!(obstacles.contains(&Obstacle::Unpushed { commits: 1 }));
        assert!(obstacles.contains(&Obstacle::Lock));
    }

    #[test]
    fn a_clean_repository_with_nothing_else_has_no_known_obstacle() {
        let (family, obstacles) = classify(&facts(VcsState::Clean));
        assert_eq!(family, Family::NoKnownObstacle);
        assert!(obstacles.is_empty());
    }

    #[test]
    fn no_full_scan_during_a_wave() {
        assert_eq!(
            decide(Requester::Automatic, true, None, None),
            Action::Refresh
        );
    }

    #[test]
    fn a_human_can_force_a_scan_during_a_wave() {
        assert_eq!(
            decide(Requester::Human { force: true }, true, Some(60), Some(60)),
            Action::FullScan
        );
    }

    #[test]
    fn twenty_agents_trigger_only_one_measurement() {
        assert_eq!(
            decide(Requester::Agent, false, None, Some(60)),
            Action::Nothing
        );
    }

    #[test]
    fn an_agent_never_triggers_a_full_scan() {
        assert_eq!(decide(Requester::Agent, false, None, None), Action::Refresh);
    }

    #[test]
    fn at_most_one_full_scan_per_hour() {
        assert_ne!(
            decide(Requester::Automatic, false, Some(3_599), None),
            Action::FullScan
        );
        assert_eq!(
            decide(Requester::Automatic, false, Some(3_600), None),
            Action::FullScan
        );
    }

    #[test]
    fn an_action_serializes_to_the_french_wire_value() {
        assert_eq!(
            serde_json::to_string(&Action::FullScan).unwrap(),
            "\"parcours_complet\""
        );
        assert_eq!(
            serde_json::to_string(&Action::Refresh).unwrap(),
            "\"rafraichissement\""
        );
        assert_eq!(serde_json::to_string(&Action::Nothing).unwrap(), "\"rien\"");
    }
}
