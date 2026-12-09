use crate::sample::Sample;
use crate::thresholds::Thresholds;

/// Bytes per second, positive when free space is falling.
///
/// Keeps only samples whose instant is still inside the window.
/// Returns `None` when fewer than two remain, or when the first and the
/// last are less than 60 s apart (one isolated measurement is not a slope).
pub fn rate(samples: &[Sample], now: u64, window_s: u64) -> Option<f64> {
    // `instant > now - window_s`, written without an integer underflow:
    // at now=60 with a 300 s window, the sample at 0 is inside the window.
    let mut window: Vec<&Sample> = samples
        .iter()
        .filter(|sample| sample.instant.saturating_add(window_s) > now)
        .collect();
    window.sort_by_key(|sample| sample.instant);
    if window.len() < 2 {
        return None;
    }
    let first = window[0];
    let last = window[window.len() - 1];
    let span_s = last.instant - first.instant;
    if span_s < 60 {
        return None;
    }
    Some((first.free as f64 - last.free as f64) / span_s as f64)
}

/// Seconds until full, from the more pessimistic (larger) of the two
/// available rates. `None` when free space is not falling, or when no
/// window has enough history.
pub fn time_remaining(samples: &[Sample], now: u64, thresholds: &Thresholds) -> Option<u64> {
    let short = rate(samples, now, thresholds.short_window_s);
    let long = rate(samples, now, thresholds.long_window_s);
    let fastest = short
        .into_iter()
        .chain(long)
        .max_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))?;
    if fastest <= 0.0 {
        return None;
    }
    let last = samples.iter().max_by_key(|sample| sample.instant)?;
    Some((last.free as f64 / fastest) as u64)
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

    #[test]
    fn a_stable_disk_has_no_time_remaining() {
        let samples = vec![sample(0, 400, 0), sample(60, 400, 0), sample(120, 400, 0)];
        assert_eq!(time_remaining(&samples, 120, &Thresholds::default()), None);
    }

    #[test]
    fn the_rate_is_positive_when_the_disk_fills() {
        let samples = vec![sample(0, 221, 30), sample(60, 218, 30)];
        let measured = rate(&samples, 60, 300).unwrap();
        assert!((measured - 3.0 * GIB as f64 / 60.0).abs() < 1.0);
    }

    #[test]
    fn less_than_a_minute_of_history_yields_no_rate() {
        let samples = vec![sample(0, 221, 0), sample(30, 220, 0)];
        assert_eq!(rate(&samples, 30, 300), None);
    }

    #[test]
    fn a_sleep_gap_yields_no_rate() {
        let samples = vec![sample(0, 400, 0), sample(18_000, 399, 0)];
        assert_eq!(rate(&samples, 18_000, 300), None);
    }

    #[test]
    fn time_remaining_uses_the_more_pessimistic_window() {
        let mut samples = Vec::new();
        let mut instant = 0;
        while instant <= 3_600 {
            samples.push(sample(instant, 400, 0));
            instant += 60;
        }
        let mut free = 400;
        let mut instant = 3_660;
        while instant <= 3_900 {
            free -= 3;
            samples.push(sample(instant, free, 8));
            instant += 60;
        }
        let remaining = time_remaining(&samples, 3_900, &Thresholds::default()).unwrap();
        assert!(
            (remaining as i64 - 7_700).abs() <= 1,
            "unexpected remaining: {remaining}"
        );
    }
}
