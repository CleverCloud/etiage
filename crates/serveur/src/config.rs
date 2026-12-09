use std::path::{Path, PathBuf};

use serde::Deserialize;

use etiage_coeur::Thresholds;

/// Daemon configuration. `config.json` in the data directory; a missing
/// file means the defaults. A partial file is valid.
#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct Config {
    pub volume: PathBuf,
    #[serde(rename = "racines")]
    pub roots: Vec<PathBuf>,
    #[serde(rename = "seuils")]
    pub thresholds: Thresholds,
    #[serde(rename = "periode_s")]
    pub period_s: u64,
    pub port_mcp: u16,
    pub port_cli: u16,
    pub charge_max: f64,
    /// Pause between two directories when the load exceeds `charge_max`.
    /// 30 s in production; a test sets it to 0 to stop without waiting.
    pub pause_charge_s: u64,
    #[serde(rename = "domicile")]
    pub home: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        Self {
            volume: PathBuf::from("/System/Volumes/Data"),
            roots: vec![home.join("work")],
            thresholds: Thresholds::default(),
            period_s: 30,
            port_mcp: 47_113,
            port_cli: 47_114,
            charge_max: 60.0,
            pause_charge_s: 30,
            home,
        }
    }
}

impl Config {
    pub fn load(directory: &Path) -> anyhow::Result<Config> {
        let path = directory.join("config.json");
        match std::fs::read_to_string(&path) {
            Ok(contents) => Ok(serde_json::from_str(&contents)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_file_keeps_the_load_pause() {
        let config: Config = serde_json::from_str(r#"{"charge_max": 10.0}"#).unwrap();
        assert_eq!(config.pause_charge_s, 30);
        assert_eq!(config.charge_max, 10.0);
        assert_eq!(config.period_s, Config::default().period_s);
    }
}
