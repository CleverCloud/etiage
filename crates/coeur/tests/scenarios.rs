//! Replayed scenarios: each measured episode from the spec becomes a
//! sequence of samples interpolated every 30 s and fed to the engine.

use std::path::PathBuf;

use etiage_coeur::{Engine, Event, GIB, Level, Sample, Thresholds};

fn data_file(name: &str) -> PathBuf {
    // The fixture directory keeps its on-disk name.
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../donnees")
        .join(name)
}

/// Reads a CSV `secondes,gio_libres,rustc`, interpolates linearly at a
/// 30 s step (`rustc` keeps the previous point's value), and replays the engine.
fn replay(path: &PathBuf) -> Vec<(u64, Event)> {
    let contents = std::fs::read_to_string(path).unwrap();
    let mut lines = contents.lines();
    assert_eq!(lines.next().unwrap(), "secondes,gio_libres,rustc");
    let points: Vec<(u64, f64, u32)> = lines
        .map(|line| {
            let mut parts = line.split(',');
            (
                parts.next().unwrap().parse().unwrap(),
                parts.next().unwrap().parse().unwrap(),
                parts.next().unwrap().parse().unwrap(),
            )
        })
        .collect();

    let mut samples = Vec::new();
    for (i, &(t0, g0, r0)) in points.iter().enumerate() {
        match points.get(i + 1) {
            Some(&(t1, g1, _)) => {
                let mut instant = t0;
                while instant < t1 {
                    let gib = g0 + (g1 - g0) * (instant - t0) as f64 / (t1 - t0) as f64;
                    samples.push(Sample {
                        instant,
                        free: (gib * GIB as f64) as u64,
                        total: 1_862 * GIB,
                        rustc: r0,
                    });
                    instant += 30;
                }
            }
            None => samples.push(Sample {
                instant: t0,
                free: (g0 * GIB as f64) as u64,
                total: 1_862 * GIB,
                rustc: r0,
            }),
        }
    }

    let mut engine = Engine::new(Thresholds::default());
    let mut events = Vec::new();
    for sample in samples {
        for event in engine.advance(sample) {
            events.push((sample.instant, event));
        }
    }
    events
}

#[test]
fn the_12_november_wave_reaches_alerte_in_under_five_minutes() {
    let events = replay(&data_file("2026-11-12-vague.csv"));
    let (instant, _) = events
        .iter()
        .find(|(_, event)| {
            matches!(
                event,
                Event::Rise {
                    to: Level::Alerte,
                    ..
                }
            )
        })
        .expect("a rise to Alerte is expected");
    assert!(
        *instant <= 300,
        "rise to Alerte at t={instant}, expected before 300 s"
    );
}

#[test]
fn the_12_november_wave_does_not_reach_critique() {
    let events = replay(&data_file("2026-11-12-vague.csv"));
    assert!(
        events.iter().all(|(_, event)| !matches!(
            event,
            Event::Rise {
                to: Level::Critique,
                ..
            }
        )),
        "{events:?}"
    );
}

#[test]
fn a_disk_stable_at_400_gib_says_nothing_for_24_hours() {
    let events = replay(&data_file("stable-400.csv"));
    assert!(events.is_empty(), "{events:?}");
}
