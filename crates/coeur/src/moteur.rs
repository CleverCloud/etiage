use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::echantillon::Echantillon;
use crate::niveau::{Niveau, niveau_brut};
use crate::seuils::Seuils;
use crate::vitesse::{debit, temps_restant};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Evenement {
    Montee { de: Niveau, vers: Niveau },
    Descente { de: Niveau, vers: Niveau },
    Rappel { niveau: Niveau },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Etat {
    pub niveau: Niveau,
    pub depuis: u64,
    pub libres: u64,
    pub total: u64,
    pub debit_court: Option<f64>,
    pub debit_long: Option<f64>,
    pub restant_s: Option<u64>,
    pub en_vague: bool,
    pub rustc: u32,
}

/// Moteur de niveaux : reçoit des échantillons, rend des décisions.
/// Ne touche ni à l'horloge ni au disque.
pub struct Moteur {
    seuils: Seuils,
    echantillons: VecDeque<Echantillon>,
    vu: bool,
    niveau: Niveau,
    depuis: u64,
    /// Instant du dernier échantillon dont le niveau brut était au moins le
    /// niveau courant : la descente se compte à partir de là.
    dernier_a_niveau: u64,
    /// Pire niveau brut observé depuis que le brut est sous le niveau courant.
    pire_depuis: Option<Niveau>,
    /// Espace libre mémorisé à la dernière montée : les rappels se comptent depuis là.
    ref_rappel: Option<u64>,
    acquitte_jusqu_a: Option<u64>,
    rustc_avant_dernier: Option<u32>,
    dernier: Option<Echantillon>,
    debit_court: Option<f64>,
    debit_long: Option<f64>,
    restant_s: Option<u64>,
    en_vague: bool,
}

impl Moteur {
    pub fn new(seuils: Seuils) -> Self {
        Self {
            seuils,
            echantillons: VecDeque::new(),
            vu: false,
            niveau: Niveau::Ok,
            depuis: 0,
            dernier_a_niveau: 0,
            pire_depuis: None,
            ref_rappel: None,
            acquitte_jusqu_a: None,
            rustc_avant_dernier: None,
            dernier: None,
            debit_court: None,
            debit_long: None,
            restant_s: None,
            en_vague: false,
        }
    }

    /// Échantillons relus de l'historique au démarrage : nourrit les fenêtres
    /// sans émettre. `etat()` reste `None` tant qu'aucun `avancer` n'a eu lieu.
    pub fn amorcer(&mut self, passes: &[Echantillon]) {
        for e in passes {
            self.pousser(*e);
        }
    }

    pub fn avancer(&mut self, e: Echantillon) -> Vec<Evenement> {
        self.pousser(e);
        self.vu = true;
        self.dernier = Some(e);
        self.debit_court = debit(&self.fenetre(), e.instant, self.seuils.fenetre_courte_s);
        self.debit_long = debit(&self.fenetre(), e.instant, self.seuils.fenetre_longue_s);
        self.restant_s = temps_restant(&self.fenetre(), e.instant, &self.seuils);
        self.en_vague = self
            .rustc_avant_dernier
            .is_some_and(|a| a > self.seuils.seuil_vague)
            && e.rustc > self.seuils.seuil_vague;
        self.rustc_avant_dernier = Some(e.rustc);

        let brut = niveau_brut(e.libres, self.restant_s, &self.seuils);
        let mut evenements = Vec::new();

        if brut > self.niveau {
            // Une montée est immédiate et annule tout acquittement.
            evenements.push(Evenement::Montee {
                de: self.niveau,
                vers: brut,
            });
            self.niveau = brut;
            self.depuis = e.instant;
            self.dernier_a_niveau = e.instant;
            self.pire_depuis = None;
            self.ref_rappel = Some(e.libres);
            self.acquitte_jusqu_a = None;
        } else if brut == self.niveau {
            self.dernier_a_niveau = e.instant;
            self.pire_depuis = None;
        } else {
            // Descente seulement après `descente_s` consécutives sous le niveau.
            let pire = self.pire_depuis.unwrap_or(brut).max(brut);
            if e.instant - self.dernier_a_niveau >= self.seuils.descente_s {
                evenements.push(Evenement::Descente {
                    de: self.niveau,
                    vers: pire,
                });
                self.niveau = pire;
                self.depuis = e.instant;
                self.dernier_a_niveau = e.instant;
                self.pire_depuis = None;
            } else {
                self.pire_depuis = Some(pire);
            }
        }

        // Rappel si la situation a empiré depuis la dernière alerte.
        let seuil_rappel = match self.niveau {
            Niveau::Alerte => Some(self.seuils.rappel_alerte),
            Niveau::Critique => Some(self.seuils.rappel_critique),
            _ => None,
        };
        if let (Some(seuil), Some(reference)) = (seuil_rappel, self.ref_rappel) {
            let acquitte = self.acquitte_jusqu_a.is_some_and(|j| e.instant < j);
            if !acquitte && reference.saturating_sub(e.libres) >= seuil {
                evenements.push(Evenement::Rappel {
                    niveau: self.niveau,
                });
                self.ref_rappel = Some(e.libres);
            }
        }

        evenements
    }

    pub fn etat(&self) -> Option<Etat> {
        let dernier = self.dernier?;
        Some(Etat {
            niveau: self.niveau,
            depuis: self.depuis,
            libres: dernier.libres,
            total: dernier.total,
            debit_court: self.debit_court,
            debit_long: self.debit_long,
            restant_s: self.restant_s,
            en_vague: self.en_vague,
            rustc: dernier.rustc,
        })
    }

    pub fn acquitter(&mut self, jusqu_a: u64) {
        self.acquitte_jusqu_a = Some(jusqu_a);
    }

    pub fn acquitte_jusqu_a(&self) -> Option<u64> {
        self.acquitte_jusqu_a
    }

    fn fenetre(&self) -> Vec<Echantillon> {
        self.echantillons.iter().copied().collect()
    }

    fn pousser(&mut self, e: Echantillon) {
        self.echantillons.push_back(e);
        let f = self.seuils.fenetre_longue_s;
        while let Some(front) = self.echantillons.front() {
            if front.instant.saturating_add(f) <= e.instant {
                self.echantillons.pop_front();
            } else {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GIO;
    use crate::echantillon::Echantillon;
    use crate::seuils::Seuils;

    fn ech(instant: u64, libres_gio: u64, rustc: u32) -> Echantillon {
        Echantillon {
            instant,
            libres: libres_gio * GIO,
            total: 1_862 * GIO,
            rustc,
        }
    }

    fn moteur() -> Moteur {
        Moteur::new(Seuils::default())
    }

    #[test]
    fn une_montee_est_immediate() {
        let mut m = moteur();
        assert!(m.avancer(ech(0, 310, 0)).is_empty());
        assert_eq!(
            m.avancer(ech(30, 290, 0)),
            vec![Evenement::Montee {
                de: Niveau::Ok,
                vers: Niveau::Attention
            }]
        );
    }

    #[test]
    fn un_niveau_ne_redescend_pas_avant_dix_minutes() {
        let mut m = moteur();
        m.avancer(ech(0, 290, 0)); // entre en Attention
        let mut evenements = Vec::new();
        let mut t = 30;
        while t <= 570 {
            evenements.extend(m.avancer(ech(t, 310, 0)));
            t += 30;
        }
        assert!(evenements.is_empty(), "{evenements:?}");
        let e = m.avancer(ech(600, 310, 0));
        assert_eq!(
            e,
            vec![Evenement::Descente {
                de: Niveau::Attention,
                vers: Niveau::Ok
            }]
        );
    }

    /// Seuils dont le critère « temps restant » est désactivé, pour isoler
    /// l'anti-rebond du critère « espace libre ».
    fn seuils_sans_restant() -> Seuils {
        let mut s = Seuils::default();
        s.attention.restant_s = 0;
        s.alerte.restant_s = 0;
        s.critique.restant_s = 0;
        s
    }

    #[test]
    fn un_aller_retour_autour_d_un_seuil_ne_produit_qu_une_alerte() {
        let mut m = Moteur::new(seuils_sans_restant());
        let mut tous = m.avancer(ech(0, 290, 0));
        let mut t = 30;
        while t <= 300 {
            tous.extend(m.avancer(ech(t, 310, 0)));
            t += 30;
        }
        tous.extend(m.avancer(ech(330, 290, 0)));
        assert_eq!(
            tous,
            vec![Evenement::Montee {
                de: Niveau::Ok,
                vers: Niveau::Attention
            }]
        );
    }

    #[test]
    fn pas_de_rappel_si_rien_n_empire() {
        let mut m = moteur();
        let mut tous = m.avancer(ech(0, 140, 0)); // Montee vers Alerte
        let mut t = 60;
        while t <= 172_800 {
            tous.extend(m.avancer(ech(t, 140, 0)));
            t += 60;
        }
        assert_eq!(
            tous,
            vec![Evenement::Montee {
                de: Niveau::Ok,
                vers: Niveau::Alerte
            }]
        );
    }

    #[test]
    fn un_rappel_en_alerte_tous_les_vingt_gio_perdus() {
        // Échantillons espacés d'une heure : aucun débit calculable, le
        // niveau ne vient que de l'espace libre.
        let mut m = moteur();
        let mut tous = m.avancer(ech(0, 140, 0));
        tous.extend(m.avancer(ech(3_600, 121, 0)));
        tous.extend(m.avancer(ech(7_200, 119, 0)));
        tous.extend(m.avancer(ech(10_800, 100, 0)));
        tous.extend(m.avancer(ech(14_400, 99, 0)));
        assert_eq!(
            tous,
            vec![
                Evenement::Montee {
                    de: Niveau::Ok,
                    vers: Niveau::Alerte
                },
                Evenement::Rappel {
                    niveau: Niveau::Alerte
                },
                Evenement::Rappel {
                    niveau: Niveau::Alerte
                },
            ]
        );
    }

    #[test]
    fn un_rappel_en_critique_tous_les_cinq_gio_perdus() {
        let mut m = moteur();
        let mut tous = m.avancer(ech(0, 45, 0)); // Montee vers Critique
        tous.extend(m.avancer(ech(60, 39, 0)));
        assert_eq!(
            tous,
            vec![
                Evenement::Montee {
                    de: Niveau::Ok,
                    vers: Niveau::Critique
                },
                Evenement::Rappel {
                    niveau: Niveau::Critique
                },
            ]
        );
    }

    #[test]
    fn l_acquittement_fait_taire_les_rappels_mais_pas_une_montee() {
        let mut m = moteur();
        let mut tous = m.avancer(ech(0, 140, 0)); // Alerte, référence 140
        m.acquitter(4 * 3_600);
        tous.extend(m.avancer(ech(3_600, 110, 0))); // rappel étouffé
        tous.extend(m.avancer(ech(7_200, 45, 0))); // la montée passe quand même
        assert_eq!(
            tous,
            vec![
                Evenement::Montee {
                    de: Niveau::Ok,
                    vers: Niveau::Alerte
                },
                Evenement::Montee {
                    de: Niveau::Alerte,
                    vers: Niveau::Critique
                },
            ]
        );
    }

    #[test]
    fn la_vague_demande_deux_echantillons_consecutifs() {
        let mut m = moteur();
        m.avancer(ech(0, 400, 30));
        m.avancer(ech(30, 400, 2));
        assert!(!m.etat().unwrap().en_vague);
        m.avancer(ech(60, 400, 30));
        m.avancer(ech(90, 400, 30));
        assert!(m.etat().unwrap().en_vague);
    }

    #[test]
    fn amorcer_n_emet_rien() {
        let mut m = moteur();
        m.amorcer(&[ech(0, 140, 30)]);
        assert!(m.etat().is_none());
        let e = m.avancer(ech(3_600, 125, 30));
        assert_eq!(
            e,
            vec![Evenement::Montee {
                de: Niveau::Ok,
                vers: Niveau::Alerte
            }]
        );
    }
}
