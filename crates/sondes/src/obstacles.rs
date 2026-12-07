use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use etiage_coeur::{EtatVcs, Faits, Genre};

use super::parcours::Trouve;

/// Un service launchd et les chemins absolus qu'il désigne.
#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    pub plist: PathBuf,
    pub chemins: Vec<PathBuf>,
}

/// Contexte utile pour établir les faits d'un élément trouvé.
#[derive(Clone, Debug, Default)]
pub struct Contexte {
    pub compilations: Vec<PathBuf>,
    pub services: Vec<Service>,
}

/// LaunchAgents de l'utilisateur, LaunchAgents et LaunchDaemons du système.
/// Chaque plist est lu via `plutil` (gère les plists binaires) ; un plist
/// illisible est ignoré.
pub fn services(domicile: &Path) -> Vec<Service> {
    let mut dossiers = vec![
        domicile.join("Library/LaunchAgents"),
        PathBuf::from("/Library/LaunchAgents"),
        PathBuf::from("/Library/LaunchDaemons"),
    ];
    let mut v = Vec::new();
    for dossier in dossiers.drain(..) {
        let Ok(entries) = std::fs::read_dir(&dossier) else {
            continue;
        };
        for entry in entries.flatten() {
            let chemin = entry.path();
            if chemin.extension().is_some_and(|e| e == "plist")
                && let Some(s) = lire_service(&chemin)
            {
                v.push(s);
            }
        }
    }
    v
}

fn lire_service(plist: &Path) -> Option<Service> {
    let sortie = Command::new("plutil")
        .arg("-convert")
        .arg("json")
        .arg("-o")
        .arg("-")
        .arg(plist)
        .output()
        .ok()?;
    if !sortie.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&sortie.stdout).ok()?;
    let mut chemins = Vec::new();
    match json.get("Program").and_then(|v| v.as_str()) {
        Some(p) if p.starts_with('/') => chemins.push(PathBuf::from(p)),
        _ => {}
    }
    if let Some(args) = json.get("ProgramArguments").and_then(|v| v.as_array()) {
        for a in args.iter().filter_map(|v| v.as_str()) {
            if a.starts_with('/') {
                chemins.push(PathBuf::from(a));
            }
        }
    }
    Some(Service {
        plist: plist.to_path_buf(),
        chemins,
    })
}

/// Exécute une commande avec une échéance de 10 s. `None` si elle échoue,
/// dépasse l'échéance, ou rend un code non nul.
fn commande_bornee(args: &[&str], cwd: Option<&Path>) -> Option<String> {
    let mut cmd = Command::new(args[0]);
    cmd.args(&args[1..])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    let mut fils = cmd.spawn().ok()?;
    let echeance = Instant::now() + Duration::from_secs(10);
    loop {
        match fils.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() > echeance {
                    let _ = fils.kill();
                    let _ = fils.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    }
    let out = fils.wait_with_output().ok()?;
    if out.status.success() {
        String::from_utf8(out.stdout).ok()
    } else {
        None
    }
}

/// État VCS d'un projet : `git` si `.git` est présent (dépôt, worktree,
/// colocalisé ou non), `jj` sinon si `.jj` est présent, `SansObjet` sinon.
/// Toute commande qui échoue ou dépasse 10 s donne `Indetermine`.
pub fn etat_vcs(projet: &Path) -> EtatVcs {
    let git = projet.join(".git");
    let jj = projet.join(".jj");
    let a_git = std::fs::symlink_metadata(&git).is_ok(); // répertoire ou fichier (worktree)
    let a_jj = std::fs::symlink_metadata(&jj).is_ok();
    if !a_git && !a_jj {
        return EtatVcs::SansObjet;
    }
    let p = projet.to_string_lossy();
    let (non_commites, non_pousses) = if a_git {
        let statut = commande_bornee(&["git", "-C", &p, "status", "--porcelain"], None);
        let pushes = commande_bornee(
            &[
                "git",
                "-C",
                &p,
                "rev-list",
                "--count",
                "HEAD",
                "--not",
                "--remotes",
            ],
            None,
        );
        match (statut, pushes) {
            (Some(s), Some(n)) => (
                s.lines().filter(|l| !l.is_empty()).count() as u32,
                n.trim().parse().unwrap_or(u32::MAX),
            ),
            _ => return EtatVcs::Indetermine,
        }
    } else {
        let diff = commande_bornee(&["jj", "-R", &p, "diff", "--summary"], None);
        let distants = commande_bornee(
            &[
                "jj",
                "-R",
                &p,
                "log",
                "--no-graph",
                "-r",
                // `@` est le commit de copie de travail. Vide, il n'est jamais
                // poussé : le compter ferait de tout dépôt propre un dépôt sale.
                "remote_bookmarks()..@ ~ (empty() & @)",
                "-T",
                "commit_id ++ \"\\n\"",
            ],
            None,
        );
        match (diff, distants) {
            (Some(d), Some(n)) => (
                d.lines().filter(|l| !l.is_empty()).count() as u32,
                n.lines().filter(|l| !l.is_empty()).count() as u32,
            ),
            _ => return EtatVcs::Indetermine,
        }
    };
    if non_commites == 0 && non_pousses == 0 {
        EtatVcs::Propre
    } else {
        EtatVcs::Sale {
            non_commites,
            non_pousses,
        }
    }
}

/// `flock(LOCK_EX | LOCK_NB)` puis relâchement immédiat.
/// Fichier absent → `None`. Ne s'applique qu'au cache `uv`.
pub fn verrou_tenu(fichier_verrou: &Path) -> Option<bool> {
    use std::os::unix::io::AsRawFd;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(fichier_verrou)
        .ok()?;
    let fd = f.as_raw_fd();
    // SAFETY : `fd` est un descripteur ouvert.
    let r = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
    if r == 0 {
        // SAFETY : on relâche immédiatement le verrou acquis.
        unsafe { libc::flock(fd, libc::LOCK_UN) };
        Some(false)
    } else if std::io::Error::last_os_error().raw_os_error() == Some(libc::EWOULDBLOCK) {
        Some(true)
    } else {
        None
    }
}

/// Établit les faits d'un élément trouvé, en lecture seule.
pub fn faits(t: &Trouve, ctx: &Contexte) -> Faits {
    // Une compilation a son répertoire de travail dans le projet (ou dedans).
    let compilation_en_cours = t
        .projet
        .as_ref()
        .is_some_and(|p| ctx.compilations.iter().any(|c| c.starts_with(p)));
    // Un service désigne un fichier sous l'élément.
    let service = ctx
        .services
        .iter()
        .find(|s| s.chemins.iter().any(|c| c.starts_with(&t.chemin)))
        .map(|s| s.plist.to_string_lossy().into_owned());
    let vcs = match t.genre {
        Genre::CacheOutil => EtatVcs::SansObjet,
        _ => match &t.projet {
            Some(p) => etat_vcs(p),
            None => EtatVcs::SansObjet,
        },
    };
    // Seul le cache uv tient un verrou.
    let verrou = if t.genre == Genre::CacheOutil && t.chemin.ends_with(".cache/uv") {
        verrou_tenu(&t.chemin.join(".lock"))
    } else {
        None
    };
    Faits {
        compilation_en_cours,
        service,
        vcs,
        verrou,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COMPTEUR: AtomicU32 = AtomicU32::new(0);

    fn tmp() -> PathBuf {
        let n = COMPTEUR.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("etiage-obstacles-{}-{}", std::process::id(), n))
    }

    fn git(p: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(p)
            .arg("-c")
            .arg("user.email=t@t")
            .arg("-c")
            .arg("user.name=t")
            .arg("-c")
            .arg("commit.gpgsign=false")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} a échoué : {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn un_plist_qui_lance_un_binaire_sous_target_est_un_obstacle() {
        let d = tmp();
        let p = d.join("p");
        std::fs::create_dir_all(p.join("target/release")).unwrap();
        std::fs::write(p.join("target/release/d"), "binaire").unwrap();
        let agents = d.join("Library/LaunchAgents");
        std::fs::create_dir_all(&agents).unwrap();
        let plist = agents.join("org.test.d.plist");
        std::fs::write(
            &plist,
            format!(
                "{{\"Label\":\"org.test.d\",\"Program\":\"{}\"}}",
                p.join("target/release/d").display()
            ),
        )
        .unwrap();
        let serv = services(&d);
        let t = Trouve {
            chemin: p.join("target"),
            genre: Genre::Target,
            projet: Some(p.clone()),
        };
        let f = faits(
            &t,
            &Contexte {
                compilations: vec![],
                services: serv,
            },
        );
        assert_eq!(f.service, Some(plist.to_string_lossy().into_owned()));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn un_projet_ou_cargo_tourne_est_en_compilation() {
        let d = tmp();
        let p = d.join("p");
        std::fs::create_dir_all(p.join("crates/x")).unwrap();
        let t = Trouve {
            chemin: p.join("target"),
            genre: Genre::Target,
            projet: Some(p.clone()),
        };
        let ctx = Contexte {
            compilations: vec![p.join("crates/x")],
            services: vec![],
        };
        let f = faits(&t, &ctx);
        assert!(f.compilation_en_cours);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn un_depot_git_avec_un_fichier_modifie_est_sale() {
        let d = tmp();
        let p = d.join("p");
        std::fs::create_dir_all(&p).unwrap();
        git(&p, &["init", "-q"]);
        std::fs::write(p.join("a.txt"), "a").unwrap();
        git(&p, &["add", "."]);
        git(&p, &["commit", "-q", "-m", "c1"]);
        std::fs::write(p.join("a.txt"), "modifié").unwrap();
        assert_eq!(
            etat_vcs(&p),
            EtatVcs::Sale {
                non_commites: 1,
                non_pousses: 1
            }
        );
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn un_commit_jamais_pousse_est_compte() {
        let d = tmp();
        let p = d.join("p");
        let remote = d.join("remote.git");
        std::fs::create_dir_all(&p).unwrap();
        git(&p, &["init", "-q"]);
        std::fs::write(p.join("a.txt"), "a").unwrap();
        git(&p, &["add", "."]);
        git(&p, &["commit", "-q", "-m", "c1"]);
        Command::new("git")
            .arg("init")
            .arg("-q")
            .arg("--bare")
            .arg(&remote)
            .output()
            .unwrap();
        git(&p, &["remote", "add", "origin", remote.to_str().unwrap()]);
        git(&p, &["push", "-q", "origin", "HEAD"]);
        std::fs::write(p.join("b.txt"), "b").unwrap();
        git(&p, &["add", "."]);
        git(&p, &["commit", "-q", "-m", "c2"]);
        assert_eq!(
            etat_vcs(&p),
            EtatVcs::Sale {
                non_commites: 0,
                non_pousses: 1
            }
        );
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn un_depot_pousse_et_propre_est_propre() {
        let d = tmp();
        let p = d.join("p");
        let remote = d.join("remote.git");
        std::fs::create_dir_all(&p).unwrap();
        git(&p, &["init", "-q"]);
        std::fs::write(p.join("a.txt"), "a").unwrap();
        git(&p, &["add", "."]);
        git(&p, &["commit", "-q", "-m", "c1"]);
        Command::new("git")
            .arg("init")
            .arg("-q")
            .arg("--bare")
            .arg(&remote)
            .output()
            .unwrap();
        git(&p, &["remote", "add", "origin", remote.to_str().unwrap()]);
        git(&p, &["push", "-q", "origin", "HEAD"]);
        assert_eq!(etat_vcs(&p), EtatVcs::Propre);
        std::fs::remove_dir_all(&d).ok();
    }

    fn jj(p: &Path, args: &[&str]) -> String {
        let out = Command::new("jj")
            .current_dir(p)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "jj {:?} a échoué : {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// jj colocalisé (jj 0.48) laisse git HEAD sur le parent, pas sur le
    /// commit de copie de travail vide. Un dépôt poussé et propre reste
    /// donc propre ; un fichier modifié compte comme non commité, pas
    /// comme commit non poussé.
    #[test]
    fn un_depot_jj_colocalise_propre_n_est_pas_non_pousse() {
        let d = tmp();
        let p = d.join("p");
        let remote = d.join("remote.git");
        std::fs::create_dir_all(&p).unwrap();
        git(&p, &["init", "-q"]);
        std::fs::write(p.join("a.txt"), "a").unwrap();
        git(&p, &["add", "."]);
        git(&p, &["commit", "-q", "-m", "c1"]);
        Command::new("git")
            .arg("init")
            .arg("-q")
            .arg("--bare")
            .arg(&remote)
            .output()
            .unwrap();
        git(&p, &["remote", "add", "origin", remote.to_str().unwrap()]);
        git(&p, &["push", "-q", "origin", "HEAD"]);
        let jj = Command::new("jj")
            .current_dir(&p)
            .args(["git", "init", "--colocate"])
            .output()
            .unwrap();
        assert!(
            jj.status.success(),
            "jj git init --colocate : {}",
            String::from_utf8_lossy(&jj.stderr)
        );
        assert_eq!(etat_vcs(&p), EtatVcs::Propre);
        std::fs::write(p.join("a.txt"), "modifié").unwrap();
        assert_eq!(
            etat_vcs(&p),
            EtatVcs::Sale {
                non_commites: 1,
                non_pousses: 0
            }
        );
        std::fs::remove_dir_all(&d).ok();
    }

    /// Sans `.git` à la racine, l'état vient de jj. Le commit de copie
    /// de travail vide ne doit pas compter une fois le vrai travail poussé.
    #[test]
    fn un_depot_jj_sans_git_pousse_et_propre_est_propre() {
        let d = tmp();
        let p = d.join("p");
        let remote = d.join("remote.git");
        std::fs::create_dir_all(&p).unwrap();
        jj(&p, &["git", "init", "--no-colocate"]);
        assert!(
            !p.join(".git").exists(),
            "le dépôt ne doit pas être colocalisé"
        );
        std::fs::write(p.join("a.txt"), "a").unwrap();
        jj(&p, &["commit", "-m", "c1"]);
        Command::new("git")
            .arg("init")
            .arg("-q")
            .arg("--bare")
            .arg(&remote)
            .output()
            .unwrap();
        jj(
            &p,
            &["git", "remote", "add", "origin", remote.to_str().unwrap()],
        );
        jj(&p, &["bookmark", "create", "main", "-r", "@-"]);
        jj(&p, &["git", "push", "--bookmark", "main"]);
        assert_eq!(etat_vcs(&p), EtatVcs::Propre);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn un_repertoire_sans_depot_est_sans_objet() {
        let d = tmp();
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(etat_vcs(&d), EtatVcs::SansObjet);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn un_depot_git_casse_est_indetermine() {
        let d = tmp();
        let p = d.join("p");
        std::fs::create_dir_all(p.join(".git")).unwrap();
        std::fs::write(p.join(".git/HEAD"), "").unwrap(); // HEAD vide : git échoue
        assert_eq!(etat_vcs(&p), EtatVcs::Indetermine);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn un_verrou_tenu_par_un_autre_processus_est_vu() {
        use std::os::unix::io::AsRawFd;
        let d = tmp();
        std::fs::create_dir_all(&d).unwrap();
        let lock = d.join(".lock");
        std::fs::write(&lock, "").unwrap();
        // Le test tient lui-même le verrou sur une autre description de fichier.
        let tenu = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock)
            .unwrap();
        let r = unsafe { libc::flock(tenu.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        assert_eq!(r, 0);
        assert_eq!(verrou_tenu(&lock), Some(true));
        unsafe { libc::flock(tenu.as_raw_fd(), libc::LOCK_UN) };
        drop(tenu);
        assert_eq!(verrou_tenu(&lock), Some(false));
        assert_eq!(verrou_tenu(&d.join("absent.lock")), None);
        std::fs::remove_dir_all(&d).ok();
    }
}
