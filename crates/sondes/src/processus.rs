use std::ffi::CStr;
use std::path::PathBuf;

use super::traits::SondeProcessus;

/// Liste des processus via l'API `proc_*` de macOS : aucun appel à `ps` ni `lsof`.
pub struct ProcessusMac;

/// Tous les pid du système. Un pid qui disparaît entre deux appels est ignoré.
fn tous_les_pid() -> Vec<libc::pid_t> {
    // SAFETY : le tampon reçoit des pid_t, sa taille est en octets.
    let n = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if n <= 0 {
        return Vec::new();
    }
    let mut buf = vec![0 as libc::pid_t; n as usize + 16];
    let r = unsafe {
        libc::proc_listallpids(
            buf.as_mut_ptr() as *mut libc::c_void,
            (buf.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int,
        )
    };
    if r <= 0 {
        return Vec::new();
    }
    buf.truncate(r as usize);
    buf.retain(|&p| p > 0);
    buf
}

/// Nom d'un processus (`comm`, tronqué à 16 caractères par le noyau).
fn nom_du_processus(pid: libc::pid_t) -> Option<String> {
    let mut buf = [0u8; 64];
    let r =
        unsafe { libc::proc_name(pid, buf.as_mut_ptr() as *mut libc::c_void, buf.len() as u32) };
    if r <= 0 {
        return None;
    }
    Some(String::from_utf8_lossy(&buf[..r as usize]).into_owned())
}

/// Répertoire de travail d'un processus, via `PROC_PIDVNODEPATHINFO`.
fn repertoire_de_travail(pid: libc::pid_t) -> Option<PathBuf> {
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let taille = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    // SAFETY : `info` est valide et assez grand.
    let r = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            &mut info as *mut _ as *mut libc::c_void,
            taille,
        )
    };
    if r <= 0 {
        return None; // le processus a disparu entre-temps
    }
    // vip_path est un [c_char; 32] x 32 (MAXPATHLEN = 1024) : on le aplati.
    let mut buf = [0u8; 1024];
    let mut i = 0;
    'aplatir: for chunk in info.pvi_cdir.vip_path.iter() {
        for &c in chunk.iter() {
            if i >= buf.len() {
                break 'aplatir;
            }
            buf[i] = c as u8;
            i += 1;
            if c == 0 {
                break 'aplatir;
            }
        }
    }
    if i == 0 {
        return None;
    }
    let s = CStr::from_bytes_until_nul(&buf[..i]).ok()?;
    Some(PathBuf::from(s.to_str().ok()?))
}

impl SondeProcessus for ProcessusMac {
    fn rustc(&self) -> u32 {
        tous_les_pid()
            .into_iter()
            .filter(|&pid| nom_du_processus(pid).is_some_and(|n| n == "rustc"))
            .count() as u32
    }

    fn repertoires_de_compilation(&self) -> Vec<PathBuf> {
        let mut v = Vec::new();
        for pid in tous_les_pid() {
            match nom_du_processus(pid).as_deref() {
                Some("cargo") | Some("rustc") => {
                    if let Some(cwd) = repertoire_de_travail(pid) {
                        v.push(cwd);
                    }
                }
                _ => {}
            }
        }
        v
    }

    fn charge(&self) -> f64 {
        let mut loads = [0.0f64; 3];
        // SAFETY : `loads` a la bonne taille pour 3 échantillons.
        let n = unsafe { libc::getloadavg(loads.as_mut_ptr(), 3) };
        if n > 0 { loads[0] } else { 0.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn mon_propre_repertoire_de_travail_est_lisible() {
        let tmp = std::env::temp_dir().join(format!("etiage-test-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let faux_rustc = tmp.join("rustc");
        std::fs::copy("/bin/sleep", &faux_rustc).unwrap();

        let mut fils = Command::new(&faux_rustc)
            .arg("30")
            .current_dir(&tmp)
            .spawn()
            .unwrap();

        let sonde = ProcessusMac;
        let vu = std::iter::repeat_with(|| (sonde.rustc(), sonde.repertoires_de_compilation()))
            .take(40)
            .find(|(n, cwds)| {
                *n >= 1
                    && cwds
                        .iter()
                        .any(|c| std::fs::canonicalize(c).ok() == std::fs::canonicalize(&tmp).ok())
            });

        let _ = fils.kill();
        let _ = fils.wait();
        std::fs::remove_file(&faux_rustc).ok();
        std::fs::remove_dir_all(&tmp).ok();

        let (n, cwds) = vu.expect("le faux rustc et son cwd auraient dû être vus");
        assert!(n >= 1);
        assert!(
            cwds.iter()
                .any(|c| { std::fs::canonicalize(c).ok() == std::fs::canonicalize(&tmp).ok() })
        );
    }
}
