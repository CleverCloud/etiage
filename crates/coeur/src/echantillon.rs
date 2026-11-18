use serde::{Deserialize, Serialize};

/// Un point de mesure : l'espace libre à un instant, et le nombre de
/// processus `rustc` vus à ce moment-là.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Echantillon {
    pub instant: u64,
    pub libres: u64,
    pub total: u64,
    pub rustc: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_echantillon_se_serialise_en_json() {
        let e = Echantillon {
            instant: 17,
            libres: 400 * crate::GIO,
            total: 1_862 * crate::GIO,
            rustc: 3,
        };
        let j = serde_json::to_string(&e).unwrap();
        let relu: Echantillon = serde_json::from_str(&j).unwrap();
        assert_eq!(e, relu);
    }
}
