use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use etiage_coeur::{Facts, Kind, VcsState};

use super::scan::Found;

/// A launchd service and the absolute paths it names.
#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    pub plist: PathBuf,
    pub paths: Vec<PathBuf>,
}

/// Context used to establish the facts of a found item.
#[derive(Clone, Debug, Default)]
pub struct Context {
    pub builds: Vec<PathBuf>,
    pub services: Vec<Service>,
}

/// The user's LaunchAgents, plus the system's LaunchAgents and LaunchDaemons.
/// Each plist is read via `plutil` (handles binary plists); an unreadable
/// plist is ignored.
pub fn services(home: &Path) -> Vec<Service> {
    let mut directories = vec![
        home.join("Library/LaunchAgents"),
        PathBuf::from("/Library/LaunchAgents"),
        PathBuf::from("/Library/LaunchDaemons"),
    ];
    let mut found = Vec::new();
    for directory in directories.drain(..) {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "plist")
                && let Some(service) = read_service(&path)
            {
                found.push(service);
            }
        }
    }
    found
}

fn read_service(plist: &Path) -> Option<Service> {
    let output = Command::new("plutil")
        .arg("-convert")
        .arg("json")
        .arg("-o")
        .arg("-")
        .arg(plist)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let mut paths = Vec::new();
    match json.get("Program").and_then(|value| value.as_str()) {
        Some(program) if program.starts_with('/') => paths.push(PathBuf::from(program)),
        _ => {}
    }
    if let Some(args) = json
        .get("ProgramArguments")
        .and_then(|value| value.as_array())
    {
        for arg in args.iter().filter_map(|value| value.as_str()) {
            if arg.starts_with('/') {
                paths.push(PathBuf::from(arg));
            }
        }
    }
    Some(Service {
        plist: plist.to_path_buf(),
        paths,
    })
}

/// Runs a command with a 10 s deadline. `None` if it fails, exceeds the
/// deadline, or exits non-zero.
fn bounded_command(args: &[&str], cwd: Option<&Path>) -> Option<String> {
    let mut cmd = Command::new(args[0]);
    cmd.args(&args[1..])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() > deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    }
    let output = child.wait_with_output().ok()?;
    if output.status.success() {
        String::from_utf8(output.stdout).ok()
    } else {
        None
    }
}

/// VCS state of a project: `git` if `.git` is present (repository, worktree,
/// colocated or not), otherwise `jj` if `.jj` is present, otherwise
/// `NotApplicable`. Any command that fails or exceeds 10 s yields `Unknown`.
pub fn vcs_state(project: &Path) -> VcsState {
    let git = project.join(".git");
    let jj = project.join(".jj");
    let has_git = std::fs::symlink_metadata(&git).is_ok(); // directory or file (worktree)
    let has_jj = std::fs::symlink_metadata(&jj).is_ok();
    if !has_git && !has_jj {
        return VcsState::NotApplicable;
    }
    let project_arg = project.to_string_lossy();
    let (uncommitted, unpushed) = if has_git {
        let status = bounded_command(&["git", "-C", &project_arg, "status", "--porcelain"], None);
        let count = bounded_command(
            &[
                "git",
                "-C",
                &project_arg,
                "rev-list",
                "--count",
                "HEAD",
                "--not",
                "--remotes",
            ],
            None,
        );
        match (status, count) {
            (Some(status), Some(count)) => (
                status.lines().filter(|line| !line.is_empty()).count() as u32,
                count.trim().parse().unwrap_or(u32::MAX),
            ),
            _ => return VcsState::Unknown,
        }
    } else {
        let diff = bounded_command(&["jj", "-R", &project_arg, "diff", "--summary"], None);
        let remotes = bounded_command(
            &[
                "jj",
                "-R",
                &project_arg,
                "log",
                "--no-graph",
                "-r",
                // `@` is the working-copy commit. When empty, it is never
                // pushed: counting it would mark every clean repo as dirty.
                "remote_bookmarks()..@ ~ (empty() & @)",
                "-T",
                "commit_id ++ \"\\n\"",
            ],
            None,
        );
        match (diff, remotes) {
            (Some(diff), Some(remotes)) => (
                diff.lines().filter(|line| !line.is_empty()).count() as u32,
                remotes.lines().filter(|line| !line.is_empty()).count() as u32,
            ),
            _ => return VcsState::Unknown,
        }
    };
    if uncommitted == 0 && unpushed == 0 {
        VcsState::Clean
    } else {
        VcsState::Dirty {
            uncommitted,
            unpushed,
        }
    }
}

/// `flock(LOCK_EX | LOCK_NB)` then immediate release.
/// Missing file → `None`. Applies only to the `uv` cache.
pub fn lock_held(lock_file: &Path) -> Option<bool> {
    use std::os::unix::io::AsRawFd;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock_file)
        .ok()?;
    let fd = file.as_raw_fd();
    // SAFETY: `fd` is an open descriptor.
    let result = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
    if result == 0 {
        // SAFETY: release immediately the lock just acquired.
        unsafe { libc::flock(fd, libc::LOCK_UN) };
        Some(false)
    } else if std::io::Error::last_os_error().raw_os_error() == Some(libc::EWOULDBLOCK) {
        Some(true)
    } else {
        None
    }
}

/// Establishes the facts of a found item, read-only.
pub fn facts(found: &Found, ctx: &Context) -> Facts {
    // A build's working directory is the project, or inside it.
    let build_in_progress = found
        .project
        .as_ref()
        .is_some_and(|project| ctx.builds.iter().any(|cwd| cwd.starts_with(project)));
    // A service names a file under the item.
    let service = ctx
        .services
        .iter()
        .find(|service| {
            service
                .paths
                .iter()
                .any(|path| path.starts_with(&found.path))
        })
        .map(|service| service.plist.to_string_lossy().into_owned());
    let vcs = match found.kind {
        Kind::ToolCache => VcsState::NotApplicable,
        _ => match &found.project {
            Some(project) => vcs_state(project),
            None => VcsState::NotApplicable,
        },
    };
    // Only the uv cache holds a lock.
    let lock = if found.kind == Kind::ToolCache && found.path.ends_with(".cache/uv") {
        lock_held(&found.path.join(".lock"))
    } else {
        None
    };
    Facts {
        build_in_progress,
        service,
        vcs,
        lock,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn tmp() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("etiage-obstacles-{}-{}", std::process::id(), n))
    }

    fn git(project: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(project)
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
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn a_plist_that_launches_a_binary_under_target_is_an_obstacle() {
        let dir = tmp();
        let project = dir.join("p");
        std::fs::create_dir_all(project.join("target/release")).unwrap();
        std::fs::write(project.join("target/release/d"), "binary").unwrap();
        let agents = dir.join("Library/LaunchAgents");
        std::fs::create_dir_all(&agents).unwrap();
        let plist = agents.join("org.test.d.plist");
        std::fs::write(
            &plist,
            format!(
                "{{\"Label\":\"org.test.d\",\"Program\":\"{}\"}}",
                project.join("target/release/d").display()
            ),
        )
        .unwrap();
        let found_services = services(&dir);
        let found = Found {
            path: project.join("target"),
            kind: Kind::Target,
            project: Some(project.clone()),
        };
        let established = facts(
            &found,
            &Context {
                builds: vec![],
                services: found_services,
            },
        );
        assert_eq!(
            established.service,
            Some(plist.to_string_lossy().into_owned())
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_project_where_cargo_is_running_is_building() {
        let dir = tmp();
        let project = dir.join("p");
        std::fs::create_dir_all(project.join("crates/x")).unwrap();
        let found = Found {
            path: project.join("target"),
            kind: Kind::Target,
            project: Some(project.clone()),
        };
        let ctx = Context {
            builds: vec![project.join("crates/x")],
            services: vec![],
        };
        let established = facts(&found, &ctx);
        assert!(established.build_in_progress);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_git_repo_with_a_modified_file_is_dirty() {
        let dir = tmp();
        let project = dir.join("p");
        std::fs::create_dir_all(&project).unwrap();
        git(&project, &["init", "-q"]);
        std::fs::write(project.join("a.txt"), "a").unwrap();
        git(&project, &["add", "."]);
        git(&project, &["commit", "-q", "-m", "c1"]);
        std::fs::write(project.join("a.txt"), "edited").unwrap();
        assert_eq!(
            vcs_state(&project),
            VcsState::Dirty {
                uncommitted: 1,
                unpushed: 1
            }
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_never_pushed_commit_is_counted() {
        let dir = tmp();
        let project = dir.join("p");
        let remote = dir.join("remote.git");
        std::fs::create_dir_all(&project).unwrap();
        git(&project, &["init", "-q"]);
        std::fs::write(project.join("a.txt"), "a").unwrap();
        git(&project, &["add", "."]);
        git(&project, &["commit", "-q", "-m", "c1"]);
        Command::new("git")
            .arg("init")
            .arg("-q")
            .arg("--bare")
            .arg(&remote)
            .output()
            .unwrap();
        git(
            &project,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git(&project, &["push", "-q", "origin", "HEAD"]);
        std::fs::write(project.join("b.txt"), "b").unwrap();
        git(&project, &["add", "."]);
        git(&project, &["commit", "-q", "-m", "c2"]);
        assert_eq!(
            vcs_state(&project),
            VcsState::Dirty {
                uncommitted: 0,
                unpushed: 1
            }
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_pushed_clean_repo_is_clean() {
        let dir = tmp();
        let project = dir.join("p");
        let remote = dir.join("remote.git");
        std::fs::create_dir_all(&project).unwrap();
        git(&project, &["init", "-q"]);
        std::fs::write(project.join("a.txt"), "a").unwrap();
        git(&project, &["add", "."]);
        git(&project, &["commit", "-q", "-m", "c1"]);
        Command::new("git")
            .arg("init")
            .arg("-q")
            .arg("--bare")
            .arg(&remote)
            .output()
            .unwrap();
        git(
            &project,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git(&project, &["push", "-q", "origin", "HEAD"]);
        assert_eq!(vcs_state(&project), VcsState::Clean);
        std::fs::remove_dir_all(&dir).ok();
    }

    fn jj(project: &Path, args: &[&str]) -> String {
        let out = Command::new("jj")
            .current_dir(project)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "jj {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// jj colocated (jj 0.48) leaves git HEAD on the parent, not on the
    /// empty working-copy commit. A pushed clean repo therefore stays
    /// clean; a modified file counts as uncommitted, not as an unpushed
    /// commit.
    #[test]
    fn a_clean_colocated_jj_repo_is_not_unpushed() {
        let dir = tmp();
        let project = dir.join("p");
        let remote = dir.join("remote.git");
        std::fs::create_dir_all(&project).unwrap();
        git(&project, &["init", "-q"]);
        std::fs::write(project.join("a.txt"), "a").unwrap();
        git(&project, &["add", "."]);
        git(&project, &["commit", "-q", "-m", "c1"]);
        Command::new("git")
            .arg("init")
            .arg("-q")
            .arg("--bare")
            .arg(&remote)
            .output()
            .unwrap();
        git(
            &project,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git(&project, &["push", "-q", "origin", "HEAD"]);
        let colocated = Command::new("jj")
            .current_dir(&project)
            .args(["git", "init", "--colocate"])
            .output()
            .unwrap();
        assert!(
            colocated.status.success(),
            "jj git init --colocate: {}",
            String::from_utf8_lossy(&colocated.stderr)
        );
        assert_eq!(vcs_state(&project), VcsState::Clean);
        std::fs::write(project.join("a.txt"), "edited").unwrap();
        assert_eq!(
            vcs_state(&project),
            VcsState::Dirty {
                uncommitted: 1,
                unpushed: 0
            }
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Without `.git` at the root, the state comes from jj. The empty
    /// working-copy commit must not count once the real work is pushed.
    #[test]
    fn a_pushed_clean_jj_repo_without_git_is_clean() {
        let dir = tmp();
        let project = dir.join("p");
        let remote = dir.join("remote.git");
        std::fs::create_dir_all(&project).unwrap();
        jj(&project, &["git", "init", "--no-colocate"]);
        assert!(
            !project.join(".git").exists(),
            "the repo must not be colocated"
        );
        std::fs::write(project.join("a.txt"), "a").unwrap();
        jj(&project, &["commit", "-m", "c1"]);
        Command::new("git")
            .arg("init")
            .arg("-q")
            .arg("--bare")
            .arg(&remote)
            .output()
            .unwrap();
        jj(
            &project,
            &["git", "remote", "add", "origin", remote.to_str().unwrap()],
        );
        jj(&project, &["bookmark", "create", "main", "-r", "@-"]);
        jj(&project, &["git", "push", "--bookmark", "main"]);
        assert_eq!(vcs_state(&project), VcsState::Clean);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_directory_without_a_repo_is_not_applicable() {
        let dir = tmp();
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(vcs_state(&dir), VcsState::NotApplicable);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_broken_git_repo_is_unknown() {
        let dir = tmp();
        let project = dir.join("p");
        std::fs::create_dir_all(project.join(".git")).unwrap();
        std::fs::write(project.join(".git/HEAD"), "").unwrap(); // empty HEAD: git fails
        assert_eq!(vcs_state(&project), VcsState::Unknown);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_lock_held_by_another_process_is_seen() {
        use std::os::unix::io::AsRawFd;
        let dir = tmp();
        std::fs::create_dir_all(&dir).unwrap();
        let lock = dir.join(".lock");
        std::fs::write(&lock, "").unwrap();
        // The test itself holds the lock on another file description.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock)
            .unwrap();
        let result = unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        assert_eq!(result, 0);
        assert_eq!(lock_held(&lock), Some(true));
        unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_UN) };
        drop(held);
        assert_eq!(lock_held(&lock), Some(false));
        assert_eq!(lock_held(&dir.join("absent.lock")), None);
        std::fs::remove_dir_all(&dir).ok();
    }
}
