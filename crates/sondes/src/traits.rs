use std::io;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Result of a disk measurement.
#[derive(Clone, Copy, Debug)]
pub struct Measurement {
    pub free: u64,
    pub total: u64,
}

/// Disk access, behind a trait so tests can substitute a double.
pub trait DiskProbe: Send + Sync {
    fn measure(&self) -> io::Result<Measurement>;
}

/// Process-list access, behind a trait so tests can substitute a double.
pub trait ProcessProbe: Send + Sync {
    /// Number of `rustc` processes currently running.
    fn rustc(&self) -> u32;
    /// Working directories of `cargo` and `rustc` processes.
    fn compile_directories(&self) -> Vec<PathBuf>;
    /// System load, 1-minute average.
    fn load(&self) -> f64;
}

/// Clock access, behind a trait so tests can substitute a double.
pub trait Clock: Send + Sync {
    fn now(&self) -> u64;
}

/// Sending a notification to the human, behind a trait so tests can substitute a double.
pub trait Notifier: Send + Sync {
    fn notify(&self, title: &str, body: &str);
}

/// System clock: seconds since the Unix epoch.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }
}
