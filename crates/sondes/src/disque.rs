use std::ffi::CString;
use std::io;
use std::path::PathBuf;

use super::traits::{Mesure, SondeDisque};

/// Mesure de l'espace libre par `statfs` : un appel système, pas de parcours.
pub struct DisqueStatfs {
    chemin: CString,
}

impl DisqueStatfs {
    pub fn new(chemin: PathBuf) -> Self {
        Self {
            chemin: CString::new(chemin.as_os_str().to_string_lossy().as_ref()).unwrap(),
        }
    }
}

impl SondeDisque for DisqueStatfs {
    fn mesurer(&self) -> io::Result<Mesure> {
        let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY : `stat` est valide et assez grand pour recevoir la structure.
        let r = unsafe { libc::statfs(self.chemin.as_ptr(), &mut stat) };
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        // `f_bavail` est ce que `df` affiche en « Avail » : ce qui reste
        // pour un utilisateur non privilégié.
        let bsize = stat.f_bsize as u64;
        Ok(Mesure {
            libres: stat.f_bavail * bsize,
            total: stat.f_blocks * bsize,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_volume_de_donnees_a_de_l_espace() {
        let d = DisqueStatfs::new(PathBuf::from("/System/Volumes/Data"));
        let m = d.mesurer().unwrap();
        assert!(m.libres > 0 && m.libres < m.total, "{m:?}");
    }

    #[test]
    fn un_volume_inexistant_rend_une_erreur() {
        let d = DisqueStatfs::new(PathBuf::from("/Volumes/nexiste-pas"));
        assert!(d.mesurer().is_err());
    }
}
