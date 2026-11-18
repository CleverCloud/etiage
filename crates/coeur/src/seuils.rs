use serde::{Deserialize, Serialize};

use crate::GIO;

/// Un palier de niveau : franchi si l'espace libre passe sous `libres`,
/// ou si le temps restant passe sous `restant_s`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Palier {
    pub libres: u64,
    pub restant_s: u64,
}

/// Tous les seuils, configurables. Un fichier de configuration partiel
/// est valide : les champs absents prennent les valeurs du cahier des charges.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Seuils {
    pub attention: Palier,
    pub alerte: Palier,
    pub critique: Palier,
    pub fenetre_courte_s: u64,
    pub fenetre_longue_s: u64,
    pub descente_s: u64,
    pub rappel_alerte: u64,
    pub rappel_critique: u64,
    pub seuil_vague: u32,
}

impl Default for Seuils {
    fn default() -> Self {
        Self {
            attention: Palier {
                libres: 300 * GIO,
                restant_s: 43_200,
            },
            alerte: Palier {
                libres: 150 * GIO,
                restant_s: 10_800,
            },
            critique: Palier {
                libres: 50 * GIO,
                restant_s: 2_700,
            },
            fenetre_courte_s: 300,
            fenetre_longue_s: 3_600,
            descente_s: 600,
            rappel_alerte: 20 * GIO,
            rappel_critique: 5 * GIO,
            seuil_vague: 4,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GIO;

    #[test]
    fn un_fichier_de_configuration_partiel_est_valide() {
        let s: Seuils = serde_json::from_str("{}").unwrap();
        assert_eq!(s, Seuils::default());
        let s: Seuils = serde_json::from_str("{\"seuil_vague\": 8}").unwrap();
        assert_eq!(s.seuil_vague, 8);
        assert_eq!(
            s.attention,
            Palier {
                libres: 300 * GIO,
                restant_s: 43_200
            }
        );
    }
}
