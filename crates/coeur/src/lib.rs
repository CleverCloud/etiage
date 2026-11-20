pub mod echantillon;
pub mod inventaire;
pub mod moteur;
pub mod niveau;
pub mod seuils;
pub mod texte;
pub mod vitesse;

pub use echantillon::Echantillon;
pub use inventaire::{
    Action, Demandeur, Element, EtatVcs, Faits, Famille, Genre, Inventaire, Obstacle, classer,
    decider,
};
pub use moteur::{Etat, Evenement, Moteur};
pub use niveau::{Niveau, niveau_brut};
pub use seuils::{Palier, Seuils};
pub use texte::{formater_duree, formater_nombre, nom_poste, parser_duree};
pub use vitesse::{debit, temps_restant};

pub const GIO: u64 = 1 << 30;
