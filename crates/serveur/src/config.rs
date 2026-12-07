use std::path::{Path, PathBuf};

use serde::Deserialize;

use etiage_coeur::Seuils;

/// Configuration du démon. Fichier `config.json` dans le dossier de données ;
/// absent = valeurs par défaut. Un fichier partiel est valide.
#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct Config {
    pub volume: PathBuf,
    pub racines: Vec<PathBuf>,
    pub seuils: Seuils,
    pub periode_s: u64,
    pub port_mcp: u16,
    pub port_cli: u16,
    pub charge_max: f64,
    /// Pause entre deux répertoires quand la charge dépasse `charge_max`.
    /// 30 s en production ; un test la met à 0 pour couper sans attendre.
    pub pause_charge_s: u64,
    pub domicile: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        Self {
            volume: PathBuf::from("/System/Volumes/Data"),
            racines: vec![home.join("work")],
            seuils: Seuils::default(),
            periode_s: 30,
            port_mcp: 47_113,
            port_cli: 47_114,
            charge_max: 60.0,
            pause_charge_s: 30,
            domicile: home,
        }
    }
}

impl Config {
    pub fn charger(dossier: &Path) -> anyhow::Result<Config> {
        let chemin = dossier.join("config.json");
        match std::fs::read_to_string(&chemin) {
            Ok(contenu) => Ok(serde_json::from_str(&contenu)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_fichier_partiel_garde_la_pause_de_charge() {
        let c: Config = serde_json::from_str(r#"{"charge_max": 10.0}"#).unwrap();
        assert_eq!(c.pause_charge_s, 30);
        assert_eq!(c.charge_max, 10.0);
        assert_eq!(c.periode_s, Config::default().periode_s);
    }
}
