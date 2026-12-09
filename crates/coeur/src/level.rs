use serde::{Deserialize, Serialize};

use crate::thresholds::{Step, Thresholds};

/// Alert level, from the least severe to the most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Ok,
    Attention,
    Alerte,
    Critique,
}

impl Level {
    /// Wire and display token, lowercase: "ok", "attention", "alerte", "critique".
    pub fn name(&self) -> &'static str {
        match self {
            Level::Ok => "ok",
            Level::Attention => "attention",
            Level::Alerte => "alerte",
            Level::Critique => "critique",
        }
    }
}

fn crossed(free: u64, remaining_s: Option<u64>, step: &Step) -> bool {
    free < step.free || remaining_s.is_some_and(|remaining| remaining < step.remaining_s)
}

/// The worst level whose free-space or time-remaining criterion is crossed.
pub fn raw_level(free: u64, remaining_s: Option<u64>, thresholds: &Thresholds) -> Level {
    if crossed(free, remaining_s, &thresholds.critique) {
        Level::Critique
    } else if crossed(free, remaining_s, &thresholds.alerte) {
        Level::Alerte
    } else if crossed(free, remaining_s, &thresholds.attention) {
        Level::Attention
    } else {
        Level::Ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GIB;
    use crate::thresholds::Thresholds;

    #[test]
    fn the_level_is_the_worst_of_the_two_criteria() {
        let thresholds = Thresholds::default();
        assert_eq!(
            raw_level(400 * GIB, Some(7_200), &thresholds),
            Level::Alerte
        );
        assert_eq!(raw_level(140 * GIB, None, &thresholds), Level::Alerte);
    }

    #[test]
    fn the_default_thresholds_match_the_spec() {
        let thresholds = Thresholds::default();
        assert_eq!(raw_level(299 * GIB, None, &thresholds), Level::Attention);
        assert_eq!(raw_level(149 * GIB, None, &thresholds), Level::Alerte);
        assert_eq!(raw_level(49 * GIB, None, &thresholds), Level::Critique);
        assert_eq!(raw_level(301 * GIB, None, &thresholds), Level::Ok);
    }
}
