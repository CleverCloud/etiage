pub mod echantillon;
pub mod moteur;
pub mod niveau;
pub mod seuils;
pub mod vitesse;

pub use echantillon::Echantillon;
pub use moteur::{Etat, Evenement, Moteur};
pub use niveau::{Niveau, niveau_brut};
pub use seuils::{Palier, Seuils};
pub use vitesse::{debit, temps_restant};

pub const GIO: u64 = 1 << 30;
