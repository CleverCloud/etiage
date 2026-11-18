use std::io;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Résultat d'une mesure disque.
#[derive(Clone, Copy, Debug)]
pub struct Mesure {
    pub libres: u64,
    pub total: u64,
}

/// Accès au disque, derrière un trait pour les doubles de test.
pub trait SondeDisque: Send + Sync {
    fn mesurer(&self) -> io::Result<Mesure>;
}

/// Accès à la liste des processus, derrière un trait pour les doubles de test.
pub trait SondeProcessus: Send + Sync {
    /// Nombre de processus `rustc` en cours.
    fn rustc(&self) -> u32;
    /// Répertoires de travail des processus `cargo` et `rustc`.
    fn repertoires_de_compilation(&self) -> Vec<PathBuf>;
    /// Charge système, moyenne sur 1 minute.
    fn charge(&self) -> f64;
}

/// Accès à l'horloge, derrière un trait pour les doubles de test.
pub trait Horloge: Send + Sync {
    fn maintenant(&self) -> u64;
}

/// Envoi d'une notification à l'humain, derrière un trait pour les doubles de test.
pub trait Notifieur: Send + Sync {
    fn notifier(&self, titre: &str, corps: &str);
}

/// Horloge système : secondes depuis l'époque Unix.
pub struct HorlogeSysteme;

impl Horloge for HorlogeSysteme {
    fn maintenant(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }
}
