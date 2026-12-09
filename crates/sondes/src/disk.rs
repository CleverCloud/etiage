use std::ffi::CString;
use std::io;
use std::path::PathBuf;

use super::traits::{DiskProbe, Measurement};

/// Free-space measurement via `statfs`: one syscall, no directory walk.
pub struct StatfsDisk {
    path: CString,
}

impl StatfsDisk {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path: CString::new(path.as_os_str().to_string_lossy().as_ref()).unwrap(),
        }
    }
}

impl DiskProbe for StatfsDisk {
    fn measure(&self) -> io::Result<Measurement> {
        let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY: `stat` is valid and large enough to receive the struct.
        let result = unsafe { libc::statfs(self.path.as_ptr(), &mut stat) };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        // `f_bavail` is what `df` shows as "Avail": what is left
        // for an unprivileged user.
        let bsize = stat.f_bsize as u64;
        Ok(Measurement {
            free: stat.f_bavail * bsize,
            total: stat.f_blocks * bsize,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_volume_has_free_space() {
        let disk = StatfsDisk::new(PathBuf::from("/System/Volumes/Data"));
        let measurement = disk.measure().unwrap();
        assert!(
            measurement.free > 0 && measurement.free < measurement.total,
            "{measurement:?}"
        );
    }

    #[test]
    fn a_missing_volume_returns_an_error() {
        let disk = StatfsDisk::new(PathBuf::from("/Volumes/does-not-exist"));
        assert!(disk.measure().is_err());
    }
}
