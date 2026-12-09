use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::level::{Level, raw_level};
use crate::rate::{rate, time_remaining};
use crate::sample::Sample;
use crate::thresholds::Thresholds;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Event {
    #[serde(rename = "Montee")]
    Rise {
        #[serde(rename = "de")]
        from: Level,
        #[serde(rename = "vers")]
        to: Level,
    },
    #[serde(rename = "Descente")]
    Fall {
        #[serde(rename = "de")]
        from: Level,
        #[serde(rename = "vers")]
        to: Level,
    },
    #[serde(rename = "Rappel")]
    Reminder {
        #[serde(rename = "niveau")]
        level: Level,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct State {
    #[serde(rename = "niveau")]
    pub level: Level,
    #[serde(rename = "depuis")]
    pub since: u64,
    #[serde(rename = "libres")]
    pub free: u64,
    pub total: u64,
    #[serde(rename = "debit_court")]
    pub short_rate: Option<f64>,
    #[serde(rename = "debit_long")]
    pub long_rate: Option<f64>,
    #[serde(rename = "restant_s")]
    pub remaining_s: Option<u64>,
    #[serde(rename = "en_vague")]
    pub in_wave: bool,
    pub rustc: u32,
}

/// Level engine: takes samples, returns decisions.
/// It does not touch the clock or the disk.
pub struct Engine {
    thresholds: Thresholds,
    samples: VecDeque<Sample>,
    seen: bool,
    level: Level,
    since: u64,
    /// Instant of the last sample whose raw level was at least the current
    /// level: a fall is counted from there.
    last_at_level: u64,
    /// Worst raw level seen since the raw level dropped below the current one.
    worst_since: Option<Level>,
    /// Free space remembered at the last rise: reminders are counted from there.
    reminder_ref: Option<u64>,
    acknowledged_until: Option<u64>,
    rustc_before_last: Option<u32>,
    last: Option<Sample>,
    short_rate: Option<f64>,
    long_rate: Option<f64>,
    remaining_s: Option<u64>,
    in_wave: bool,
}

impl Engine {
    pub fn new(thresholds: Thresholds) -> Self {
        Self {
            thresholds,
            samples: VecDeque::new(),
            seen: false,
            level: Level::Ok,
            since: 0,
            last_at_level: 0,
            worst_since: None,
            reminder_ref: None,
            acknowledged_until: None,
            rustc_before_last: None,
            last: None,
            short_rate: None,
            long_rate: None,
            remaining_s: None,
            in_wave: false,
        }
    }

    /// Samples reread from history at startup: fills the windows without
    /// emitting. `state()` stays `None` until `advance` has run.
    pub fn prime(&mut self, past: &[Sample]) {
        for sample in past {
            self.push(*sample);
        }
    }

    pub fn advance(&mut self, sample: Sample) -> Vec<Event> {
        self.push(sample);
        self.seen = true;
        self.last = Some(sample);
        self.short_rate = rate(
            &self.window(),
            sample.instant,
            self.thresholds.short_window_s,
        );
        self.long_rate = rate(
            &self.window(),
            sample.instant,
            self.thresholds.long_window_s,
        );
        self.remaining_s = time_remaining(&self.window(), sample.instant, &self.thresholds);
        self.in_wave = self
            .rustc_before_last
            .is_some_and(|previous| previous > self.thresholds.wave_threshold)
            && sample.rustc > self.thresholds.wave_threshold;
        self.rustc_before_last = Some(sample.rustc);

        let raw = raw_level(sample.free, self.remaining_s, &self.thresholds);
        let mut events = Vec::new();

        if raw > self.level {
            // A rise is immediate and cancels any acknowledgement.
            events.push(Event::Rise {
                from: self.level,
                to: raw,
            });
            self.level = raw;
            self.since = sample.instant;
            self.last_at_level = sample.instant;
            self.worst_since = None;
            self.reminder_ref = Some(sample.free);
            self.acknowledged_until = None;
        } else if raw == self.level {
            self.last_at_level = sample.instant;
            self.worst_since = None;
        } else {
            // A fall only after `descent_s` consecutive samples under the level.
            let worst = self.worst_since.unwrap_or(raw).max(raw);
            if sample.instant - self.last_at_level >= self.thresholds.descent_s {
                events.push(Event::Fall {
                    from: self.level,
                    to: worst,
                });
                self.level = worst;
                self.since = sample.instant;
                self.last_at_level = sample.instant;
                self.worst_since = None;
            } else {
                self.worst_since = Some(worst);
            }
        }

        // A reminder when the situation got worse since the last alert.
        let reminder_step = match self.level {
            Level::Alerte => Some(self.thresholds.alert_reminder),
            Level::Critique => Some(self.thresholds.critical_reminder),
            _ => None,
        };
        if let (Some(step), Some(reference)) = (reminder_step, self.reminder_ref) {
            let acknowledged = self
                .acknowledged_until
                .is_some_and(|until| sample.instant < until);
            if !acknowledged && reference.saturating_sub(sample.free) >= step {
                events.push(Event::Reminder { level: self.level });
                self.reminder_ref = Some(sample.free);
            }
        }

        events
    }

    pub fn state(&self) -> Option<State> {
        // `seen` is set only by `advance`. `prime` fills the windows
        // without publishing a state.
        if !self.seen {
            return None;
        }
        let last = self.last?;
        Some(State {
            level: self.level,
            since: self.since,
            free: last.free,
            total: last.total,
            short_rate: self.short_rate,
            long_rate: self.long_rate,
            remaining_s: self.remaining_s,
            in_wave: self.in_wave,
            rustc: last.rustc,
        })
    }

    pub fn acknowledge(&mut self, until: u64) {
        self.acknowledged_until = Some(until);
    }

    pub fn acknowledged_until(&self) -> Option<u64> {
        self.acknowledged_until
    }

    fn window(&self) -> Vec<Sample> {
        self.samples.iter().copied().collect()
    }

    fn push(&mut self, sample: Sample) {
        self.samples.push_back(sample);
        let horizon = self.thresholds.long_window_s;
        while let Some(front) = self.samples.front() {
            if front.instant.saturating_add(horizon) <= sample.instant {
                self.samples.pop_front();
            } else {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GIB;
    use crate::sample::Sample;
    use crate::thresholds::Thresholds;

    fn sample(instant: u64, free_gib: u64, rustc: u32) -> Sample {
        Sample {
            instant,
            free: free_gib * GIB,
            total: 1_862 * GIB,
            rustc,
        }
    }

    fn engine() -> Engine {
        Engine::new(Thresholds::default())
    }

    #[test]
    fn a_rise_is_immediate() {
        let mut engine = engine();
        assert!(engine.advance(sample(0, 310, 0)).is_empty());
        assert_eq!(
            engine.advance(sample(30, 290, 0)),
            vec![Event::Rise {
                from: Level::Ok,
                to: Level::Attention
            }]
        );
    }

    #[test]
    fn a_level_does_not_fall_before_ten_minutes() {
        let mut engine = engine();
        engine.advance(sample(0, 290, 0));
        let mut events = Vec::new();
        let mut instant = 30;
        while instant <= 570 {
            events.extend(engine.advance(sample(instant, 310, 0)));
            instant += 30;
        }
        assert!(events.is_empty(), "{events:?}");
        let events = engine.advance(sample(600, 310, 0));
        assert_eq!(
            events,
            vec![Event::Fall {
                from: Level::Attention,
                to: Level::Ok
            }]
        );
    }

    /// Thresholds with the time-remaining criterion disabled, so the
    /// free-space hysteresis can be tested on its own.
    fn thresholds_without_remaining() -> Thresholds {
        let mut thresholds = Thresholds::default();
        thresholds.attention.remaining_s = 0;
        thresholds.alerte.remaining_s = 0;
        thresholds.critique.remaining_s = 0;
        thresholds
    }

    #[test]
    fn a_round_trip_around_a_threshold_produces_only_one_alert() {
        let mut engine = Engine::new(thresholds_without_remaining());
        let mut events = engine.advance(sample(0, 290, 0));
        let mut instant = 30;
        while instant <= 300 {
            events.extend(engine.advance(sample(instant, 310, 0)));
            instant += 30;
        }
        events.extend(engine.advance(sample(330, 290, 0)));
        assert_eq!(
            events,
            vec![Event::Rise {
                from: Level::Ok,
                to: Level::Attention
            }]
        );
    }

    #[test]
    fn no_reminder_when_nothing_gets_worse() {
        let mut engine = engine();
        let mut events = engine.advance(sample(0, 140, 0));
        let mut instant = 60;
        while instant <= 172_800 {
            events.extend(engine.advance(sample(instant, 140, 0)));
            instant += 60;
        }
        assert_eq!(
            events,
            vec![Event::Rise {
                from: Level::Ok,
                to: Level::Alerte
            }]
        );
    }

    #[test]
    fn an_alerte_reminder_every_twenty_gib_lost() {
        // Samples an hour apart: no rate can be computed, so the level
        // comes only from free space.
        let mut engine = engine();
        let mut events = engine.advance(sample(0, 140, 0));
        events.extend(engine.advance(sample(3_600, 121, 0)));
        events.extend(engine.advance(sample(7_200, 119, 0)));
        events.extend(engine.advance(sample(10_800, 100, 0)));
        events.extend(engine.advance(sample(14_400, 99, 0)));
        assert_eq!(
            events,
            vec![
                Event::Rise {
                    from: Level::Ok,
                    to: Level::Alerte
                },
                Event::Reminder {
                    level: Level::Alerte
                },
                Event::Reminder {
                    level: Level::Alerte
                },
            ]
        );
    }

    #[test]
    fn a_critique_reminder_every_five_gib_lost() {
        let mut engine = engine();
        let mut events = engine.advance(sample(0, 45, 0));
        events.extend(engine.advance(sample(60, 39, 0)));
        assert_eq!(
            events,
            vec![
                Event::Rise {
                    from: Level::Ok,
                    to: Level::Critique
                },
                Event::Reminder {
                    level: Level::Critique
                },
            ]
        );
    }

    #[test]
    fn an_acknowledgement_silences_reminders_but_not_a_rise() {
        let mut engine = engine();
        let mut events = engine.advance(sample(0, 140, 0));
        engine.acknowledge(4 * 3_600);
        events.extend(engine.advance(sample(3_600, 110, 0)));
        events.extend(engine.advance(sample(7_200, 45, 0)));
        assert_eq!(
            events,
            vec![
                Event::Rise {
                    from: Level::Ok,
                    to: Level::Alerte
                },
                Event::Rise {
                    from: Level::Alerte,
                    to: Level::Critique
                },
            ]
        );
    }

    #[test]
    fn a_wave_needs_two_consecutive_samples() {
        let mut engine = engine();
        engine.advance(sample(0, 400, 30));
        engine.advance(sample(30, 400, 2));
        assert!(!engine.state().unwrap().in_wave);
        engine.advance(sample(60, 400, 30));
        engine.advance(sample(90, 400, 30));
        assert!(engine.state().unwrap().in_wave);
    }

    #[test]
    fn prime_emits_nothing() {
        let mut engine = engine();
        engine.prime(&[sample(0, 140, 30)]);
        assert!(engine.state().is_none());
        let events = engine.advance(sample(3_600, 125, 30));
        assert_eq!(
            events,
            vec![Event::Rise {
                from: Level::Ok,
                to: Level::Alerte
            }]
        );
    }
}
