use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::PathBuf;

use etiage_coeur::Sample;

/// Sample history: one JSONL file per UTC day, append-only.
/// This is the only place in the project that deletes a file (its own purge).
pub struct History {
    directory: PathBuf,
}

/// UTC civil date of an instant (seconds since the Unix epoch), via
/// Howard Hinnant's algorithm — no date dependency.
fn utc_date(instant: u64) -> (i64, u32, u32) {
    let days = (instant / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Day (days since the Unix epoch) of a civil date.
fn day_from_date(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn file_name_for(instant: u64) -> String {
    let (y, m, d) = utc_date(instant);
    // On-disk name: renaming the prefix would orphan existing files and
    // stop the purge from seeing them.
    format!("echantillons-{y:04}-{m:02}-{d:02}.jsonl")
}

/// Recognizes exactly `echantillons-YYYY-MM-DD.jsonl` with a valid date.
fn parse_file_name(name: &str) -> Option<i64> {
    let body = name.strip_prefix("echantillons-")?.strip_suffix(".jsonl")?;
    let mut parts = body.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || body.len() != 10 {
        return None;
    }
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let day = day_from_date(y, m, d);
    // Round-trip to reject impossible dates (30 February, etc.).
    if utc_date((day as u64) * 86_400) != (y, m, d) {
        return None;
    }
    Some(day)
}

impl History {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    /// Appends a sample (one JSON line) to the UTC day's file.
    /// Creates the directory if needed.
    pub fn append(&self, sample: &Sample) -> io::Result<()> {
        std::fs::create_dir_all(&self.directory)?;
        let path = self.directory.join(file_name_for(sample.instant));
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        let mut line = serde_json::to_string(sample)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        line.push('\n');
        file.write_all(line.as_bytes())
    }

    /// Reads samples with instant >= `since`, sorted by instant.
    /// A line truncated by a hard stop is ignored, without error.
    pub fn read_since(&self, since: u64) -> Vec<Sample> {
        let mut samples = Vec::new();
        let Ok(entries) = std::fs::read_dir(&self.directory) else {
            return samples;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if parse_file_name(&name).is_none() {
                continue;
            }
            let Ok(contents) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            for line in contents.lines() {
                if let Ok(sample) = serde_json::from_str::<Sample>(line)
                    && sample.instant >= since
                {
                    samples.push(sample);
                }
            }
        }
        samples.sort_by_key(|sample| sample.instant);
        samples
    }

    /// Deletes files older than 30 days. Touches only files whose name
    /// matches the history's own pattern exactly.
    /// This is the only file-deletion call in the project.
    pub fn purge(&self, now: u64) -> io::Result<u32> {
        let Ok(entries) = std::fs::read_dir(&self.directory) else {
            return Ok(0);
        };
        let current_day = (now / 86_400) as i64;
        let mut removed = 0;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(day) = parse_file_name(&name) else {
                continue;
            };
            if current_day - day > 30 {
                std::fs::remove_file(entry.path())?;
                removed += 1;
            }
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use etiage_coeur::GIB;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn test_directory() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("etiage-hist-{}-{}", std::process::id(), n))
    }

    fn sample(instant: u64, free_gib: u64) -> Sample {
        Sample {
            instant,
            free: free_gib * GIB,
            total: 1_862 * GIB,
            rustc: 0,
        }
    }

    #[test]
    fn what_is_written_can_be_read_back() {
        let directory = test_directory();
        let history = History::new(directory.clone());
        history.append(&sample(100, 400)).unwrap();
        history.append(&sample(200, 399)).unwrap();
        history.append(&sample(300, 398)).unwrap();
        let read_back = history.read_since(0);
        assert_eq!(
            read_back,
            vec![sample(100, 400), sample(200, 399), sample(300, 398)]
        );
        assert_eq!(
            history.read_since(200),
            vec![sample(200, 399), sample(300, 398)]
        );
        std::fs::remove_dir_all(&directory).ok();
    }

    #[test]
    fn a_truncated_line_is_ignored() {
        let directory = test_directory();
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join(file_name_for(1_700_000_000));
        let mut contents = serde_json::to_string(&sample(1_700_000_000, 400)).unwrap();
        contents.push('\n');
        contents.push_str(&serde_json::to_string(&sample(1_700_000_030, 399)).unwrap());
        contents.push('\n');
        contents.push_str("{\"instant\":17"); // hard stop mid-line
        std::fs::write(&path, contents).unwrap();
        let history = History::new(directory.clone());
        assert_eq!(
            history.read_since(0),
            vec![sample(1_700_000_000, 400), sample(1_700_000_030, 399)]
        );
        std::fs::remove_dir_all(&directory).ok();
    }

    #[test]
    fn purge_touches_only_its_own_files() {
        let directory = test_directory();
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("echantillons-2026-01-01.jsonl"), "x").unwrap();
        std::fs::write(directory.join("notes.txt"), "x").unwrap();
        std::fs::write(directory.join("echantillons-2026-13-99.jsonl"), "x").unwrap();
        std::fs::write(directory.join("echantillons-2026-01-01.jsonl.bak"), "x").unwrap();
        let history = History::new(directory.clone());
        // 2026-01-01 is more than 30 days before this instant.
        let now = 1_800_000_000; // 2027-01-15
        let removed = history.purge(now).unwrap();
        assert_eq!(removed, 1);
        assert!(!directory.join("echantillons-2026-01-01.jsonl").exists());
        assert!(directory.join("notes.txt").exists());
        assert!(directory.join("echantillons-2026-13-99.jsonl").exists());
        assert!(directory.join("echantillons-2026-01-01.jsonl.bak").exists());
        std::fs::remove_dir_all(&directory).ok();
    }

    #[test]
    fn purge_keeps_thirty_days() {
        let directory = test_directory();
        std::fs::create_dir_all(&directory).unwrap();
        let now = 1_800_000_000u64;
        let age_29 = directory.join(file_name_for(now - 29 * 86_400));
        let age_31 = directory.join(file_name_for(now - 31 * 86_400));
        std::fs::write(&age_29, "x").unwrap();
        std::fs::write(&age_31, "x").unwrap();
        let history = History::new(directory.clone());
        assert_eq!(history.purge(now).unwrap(), 1);
        assert!(age_29.exists());
        assert!(!age_31.exists());
        std::fs::remove_dir_all(&directory).ok();
    }

    #[test]
    fn a_missing_directory_is_created_on_write() {
        let directory = test_directory();
        let history = History::new(directory.clone());
        history.append(&sample(1_700_000_000, 400)).unwrap();
        assert_eq!(history.read_since(0), vec![sample(1_700_000_000, 400)]);
        std::fs::remove_dir_all(&directory).ok();
    }
}
