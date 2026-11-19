use serde::{Deserialize, Serialize};

use crate::seuils::{Palier, Seuils};

/// Niveau d'alerte, du moins au plus grave.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Niveau {
    Ok,
    Attention,
    Alerte,
    Critique,
}

impl Niveau {
    /// Nom en français, en minuscules : « ok », « attention », « alerte », « critique ».
    pub fn nom(&self) -> &'static str {
        match self {
            Niveau::Ok => "ok",
            Niveau::Attention => "attention",
            Niveau::Alerte => "alerte",
            Niveau::Critique => "critique",
        }
    }
}

fn franchi(libres: u64, restant_s: Option<u64>, p: &Palier) -> bool {
    libres < p.libres || restant_s.is_some_and(|r| r < p.restant_s)
}

/// Le pire niveau dont l'un des deux critères est franchi.
pub fn niveau_brut(libres: u64, restant_s: Option<u64>, s: &Seuils) -> Niveau {
    if franchi(libres, restant_s, &s.critique) {
        Niveau::Critique
    } else if franchi(libres, restant_s, &s.alerte) {
        Niveau::Alerte
    } else if franchi(libres, restant_s, &s.attention) {
        Niveau::Attention
    } else {
        Niveau::Ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GIO;
    use crate::seuils::Seuils;

    #[test]
    fn le_niveau_est_le_pire_des_deux_criteres() {
        let s = Seuils::default();
        assert_eq!(niveau_brut(400 * GIO, Some(7_200), &s), Niveau::Alerte);
        assert_eq!(niveau_brut(140 * GIO, None, &s), Niveau::Alerte);
    }

    #[test]
    fn les_seuils_par_defaut_sont_ceux_du_cahier_des_charges() {
        let s = Seuils::default();
        assert_eq!(niveau_brut(299 * GIO, None, &s), Niveau::Attention);
        assert_eq!(niveau_brut(149 * GIO, None, &s), Niveau::Alerte);
        assert_eq!(niveau_brut(49 * GIO, None, &s), Niveau::Critique);
        assert_eq!(niveau_brut(301 * GIO, None, &s), Niveau::Ok);
    }
}
