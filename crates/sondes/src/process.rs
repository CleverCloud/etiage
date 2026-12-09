use std::ffi::CStr;
use std::path::PathBuf;

use super::traits::ProcessProbe;

/// Process list via the macOS `proc_*` API: no call to `ps` or `lsof`.
pub struct MacProcesses;

/// Every pid on the system. A pid that disappears between two calls is ignored.
fn all_pids() -> Vec<libc::pid_t> {
    // SAFETY: the buffer receives `pid_t` values; its size is in bytes.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if count <= 0 {
        return Vec::new();
    }
    let mut buf = vec![0 as libc::pid_t; count as usize + 16];
    let read = unsafe {
        libc::proc_listallpids(
            buf.as_mut_ptr() as *mut libc::c_void,
            (buf.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int,
        )
    };
    if read <= 0 {
        return Vec::new();
    }
    buf.truncate(read as usize);
    buf.retain(|&pid| pid > 0);
    buf
}

/// Process name (`comm`, truncated to 16 characters by the kernel).
fn process_name(pid: libc::pid_t) -> Option<String> {
    let mut buf = [0u8; 64];
    let read =
        unsafe { libc::proc_name(pid, buf.as_mut_ptr() as *mut libc::c_void, buf.len() as u32) };
    if read <= 0 {
        return None;
    }
    Some(String::from_utf8_lossy(&buf[..read as usize]).into_owned())
}

/// Working directory of a process, via `PROC_PIDVNODEPATHINFO`.
fn working_directory(pid: libc::pid_t) -> Option<PathBuf> {
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    // SAFETY: `info` is valid and large enough.
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            &mut info as *mut _ as *mut libc::c_void,
            size,
        )
    };
    if read <= 0 {
        return None; // the process disappeared in the meantime
    }
    // vip_path is a [c_char; 32] x 32 (MAXPATHLEN = 1024): flatten it.
    let mut buf = [0u8; 1024];
    let mut index = 0;
    'flatten: for chunk in info.pvi_cdir.vip_path.iter() {
        for &byte in chunk.iter() {
            if index >= buf.len() {
                break 'flatten;
            }
            buf[index] = byte as u8;
            index += 1;
            if byte == 0 {
                break 'flatten;
            }
        }
    }
    if index == 0 {
        return None;
    }
    let text = CStr::from_bytes_until_nul(&buf[..index]).ok()?;
    Some(PathBuf::from(text.to_str().ok()?))
}

impl ProcessProbe for MacProcesses {
    fn rustc(&self) -> u32 {
        all_pids()
            .into_iter()
            .filter(|&pid| process_name(pid).is_some_and(|name| name == "rustc"))
            .count() as u32
    }

    fn compile_directories(&self) -> Vec<PathBuf> {
        let mut directories = Vec::new();
        for pid in all_pids() {
            match process_name(pid).as_deref() {
                Some("cargo") | Some("rustc") => {
                    if let Some(cwd) = working_directory(pid) {
                        directories.push(cwd);
                    }
                }
                _ => {}
            }
        }
        directories
    }

    fn load(&self) -> f64 {
        let mut loads = [0.0f64; 3];
        // SAFETY: `loads` is the right size for 3 samples.
        let count = unsafe { libc::getloadavg(loads.as_mut_ptr(), 3) };
        if count > 0 { loads[0] } else { 0.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn my_own_working_directory_is_readable() {
        let tmp = std::env::temp_dir().join(format!("etiage-test-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let fake_rustc = tmp.join("rustc");
        std::fs::copy("/bin/sleep", &fake_rustc).unwrap();

        let mut child = Command::new(&fake_rustc)
            .arg("30")
            .current_dir(&tmp)
            .spawn()
            .unwrap();

        let probe = MacProcesses;
        let seen = std::iter::repeat_with(|| (probe.rustc(), probe.compile_directories()))
            .take(40)
            .find(|(count, cwds)| {
                *count >= 1
                    && cwds.iter().any(|cwd| {
                        std::fs::canonicalize(cwd).ok() == std::fs::canonicalize(&tmp).ok()
                    })
            });

        let _ = child.kill();
        let _ = child.wait();
        std::fs::remove_file(&fake_rustc).ok();
        std::fs::remove_dir_all(&tmp).ok();

        let (count, cwds) = seen.expect("the fake rustc and its cwd should have been seen");
        assert!(count >= 1);
        assert!(
            cwds.iter()
                .any(|cwd| { std::fs::canonicalize(cwd).ok() == std::fs::canonicalize(&tmp).ok() })
        );
    }
}
