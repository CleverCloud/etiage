use serde::{Deserialize, Serialize};

use crate::GIB;

/// One level step: crossed when free space falls under `free`,
/// or when time remaining falls under `remaining_s`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    /// On-disk key stays `libres`.
    #[serde(rename = "libres")]
    pub free: u64,
    /// On-disk key stays `restant_s`.
    #[serde(rename = "restant_s")]
    pub remaining_s: u64,
}

/// Every threshold. A partial config file is valid: missing fields take
/// the spec defaults. `attention`, `alerte`, and `critique` keep those
/// JSON keys because they are the level tokens.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Thresholds {
    pub attention: Step,
    pub alerte: Step,
    pub critique: Step,
    #[serde(rename = "fenetre_courte_s")]
    pub short_window_s: u64,
    #[serde(rename = "fenetre_longue_s")]
    pub long_window_s: u64,
    #[serde(rename = "descente_s")]
    pub descent_s: u64,
    #[serde(rename = "rappel_alerte")]
    pub alert_reminder: u64,
    #[serde(rename = "rappel_critique")]
    pub critical_reminder: u64,
    #[serde(rename = "seuil_vague")]
    pub wave_threshold: u32,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            attention: Step {
                free: 300 * GIB,
                remaining_s: 43_200,
            },
            alerte: Step {
                free: 150 * GIB,
                remaining_s: 10_800,
            },
            critique: Step {
                free: 50 * GIB,
                remaining_s: 2_700,
            },
            short_window_s: 300,
            long_window_s: 3_600,
            descent_s: 600,
            alert_reminder: 20 * GIB,
            critical_reminder: 5 * GIB,
            wave_threshold: 4,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GIB;

    #[test]
    fn a_partial_config_file_is_valid() {
        let thresholds: Thresholds = serde_json::from_str("{}").unwrap();
        assert_eq!(thresholds, Thresholds::default());
        let thresholds: Thresholds = serde_json::from_str("{\"seuil_vague\": 8}").unwrap();
        assert_eq!(thresholds.wave_threshold, 8);
        assert_eq!(
            thresholds.attention,
            Step {
                free: 300 * GIB,
                remaining_s: 43_200
            }
        );
    }
}
