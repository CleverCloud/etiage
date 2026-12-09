use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use etiage_coeur::Kind;

/// A build directory or a cache found by the scan.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Found {
    #[serde(rename = "chemin")]
    pub path: PathBuf,
    #[serde(rename = "genre")]
    pub kind: Kind,
    #[serde(rename = "projet")]
    pub project: Option<PathBuf>,
}

#[derive(Clone, Debug, Default)]
pub struct Scan {
    pub found: Vec<Found>,
    pub partial: bool,
}

/// Directories we never descend into.
const IGNORES: [&str; 3] = ["node_modules", ".git", ".jj"];

/// Tool caches looked up in the home directory, `project = None`.
const TOOL_CACHES: [&str; 6] = [
    ".cache/uv",
    ".cargo/registry",
    "Library/Caches/Homebrew",
    ".npm",
    ".bun/install/cache",
    "Library/Developer/Xcode/DerivedData",
];

/// Discovers build directories under the roots, plus the home directory's
/// tool caches. Read-only: no symbolic link is followed, no volume is crossed.
pub fn full_scan(roots: &[PathBuf], home: &Path, cancel: &AtomicBool) -> Scan {
    let mut found = Vec::new();
    let mut partial = false;
    for root in roots {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            // A scan cut short must not be dated as complete, nor replace
            // already-known caches with a truncated list.
            partial = true;
            return Scan { found, partial };
        }
        match std::fs::symlink_metadata(root) {
            Ok(meta) if meta.is_dir() => {
                let dev = meta.dev();
                explore(root, dev, &mut found, &mut partial, cancel);
            }
            Ok(_) => partial = true,  // root that is not a directory
            Err(_) => partial = true, // missing root: unplugged external disk, etc.
        }
    }
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        partial = true;
        return Scan { found, partial };
    }
    for cache in TOOL_CACHES {
        let path = home.join(cache);
        if std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir()) {
            found.push(Found {
                path,
                kind: Kind::ToolCache,
                project: None,
            });
        }
    }
    Scan { found, partial }
}

/// Explores a directory and its descendants, without following links.
fn explore(
    dir: &Path,
    root_dev: u64,
    found: &mut Vec<Found>,
    partial: &mut bool,
    cancel: &AtomicBool,
) {
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        *partial = true;
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        *partial = true; // unreadable directory
        return;
    };
    for entry in entries.flatten() {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            *partial = true;
            return;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue; // disappeared in the meantime
        };
        if meta.file_type().is_symlink() {
            continue; // never follow a symbolic link
        }
        if !meta.is_dir() {
            continue;
        }
        if meta.dev() != root_dev {
            continue; // never change volume
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if IGNORES.contains(&name.as_ref()) {
            continue;
        }
        if name == "target" && is_a_target(&path) {
            let project = path.parent().map(|parent| parent.to_path_buf());
            found.push(Found {
                path: path.clone(),
                kind: Kind::Target,
                project: project.clone(),
            });
            if find_incrementals(&path, &project, found, cancel) {
                *partial = true;
                return;
            }
            continue; // do not descend into a target
        }
        explore(&path, root_dev, found, partial, cancel);
    }
}

/// A `target` directory is kept if it contains `CACHEDIR.TAG` or if its
/// parent contains `Cargo.toml`.
fn is_a_target(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir.join("CACHEDIR.TAG")).is_ok()
        || dir
            .parent()
            .is_some_and(|parent| parent.join("Cargo.toml").exists())
}

/// Looks for a target's `incremental` directories, at the recognized
/// positions: `{debug,release}/incremental`, `*/{debug,release}/incremental`
/// and `*/*/{debug,release}/incremental`. Deeper (the Android case) is ignored.
/// Returns `true` if cancellation cut the search short: the caller must mark
/// the scan partial, otherwise a missing `incremental` would look absent.
fn find_incrementals(
    target: &Path,
    project: &Option<PathBuf>,
    found: &mut Vec<Found>,
    cancel: &AtomicBool,
) -> bool {
    let mut level1 = Vec::new();
    let Ok(entries) = std::fs::read_dir(target) else {
        return false;
    };
    for entry in entries.flatten() {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return true;
        }
        let path = entry.path();
        if std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir()) {
            level1.push(path);
        }
    }
    for dir1 in &level1 {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return true;
        }
        let name1 = dir1
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name1 == "debug" || name1 == "release" {
            push_incremental(&dir1.join("incremental"), project, found);
        }
        let Ok(entries2) = std::fs::read_dir(dir1) else {
            continue;
        };
        for entry2 in entries2.flatten() {
            let dir2 = entry2.path();
            if !std::fs::symlink_metadata(&dir2).is_ok_and(|meta| meta.is_dir()) {
                continue;
            }
            let name2 = dir2
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name2 == "debug" || name2 == "release" {
                push_incremental(&dir2.join("incremental"), project, found);
                continue;
            }
            let Ok(entries3) = std::fs::read_dir(&dir2) else {
                continue;
            };
            for entry3 in entries3.flatten() {
                let dir3 = entry3.path();
                if !std::fs::symlink_metadata(&dir3).is_ok_and(|meta| meta.is_dir()) {
                    continue;
                }
                let name3 = dir3
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if name3 == "debug" || name3 == "release" {
                    push_incremental(&dir3.join("incremental"), project, found);
                }
            }
        }
    }
    false
}

fn push_incremental(path: &Path, project: &Option<PathBuf>, found: &mut Vec<Found>) {
    if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()) {
        found.push(Found {
            path: path.to_path_buf(),
            kind: Kind::Incremental,
            project: project.clone(),
        });
    }
}

/// Allocated blocks (sum of `st_blocks * 512`, an upper bound) and the latest
/// write of a path, excluding the given subpaths (so an `incremental` is not
/// counted twice inside its `target`).
/// `None` if the path is gone or the walk is cancelled.
pub fn measure(path: &Path, exclude: &[PathBuf], cancel: &AtomicBool) -> Option<(u64, u64)> {
    let root = std::fs::symlink_metadata(path).ok()?;
    let mut bytes = root.blocks() * 512;
    let mut max_mtime = root.mtime().max(0) as u64;
    let exclude: HashSet<&PathBuf> = exclude.iter().collect();
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let first = stack.is_empty() && dir == path;
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if first && error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(_) => continue, // unreadable subdirectory: skip, do not stop
        };
        for entry in entries.flatten() {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return None;
            }
            let child = entry.path();
            if exclude.contains(&child) {
                continue; // excluded from the total (e.g. a target's incremental)
            }
            let Ok(meta) = std::fs::symlink_metadata(&child) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            bytes += meta.blocks() * 512;
            max_mtime = max_mtime.max(meta.mtime().max(0) as u64);
            if meta.is_dir() {
                stack.push(child);
            }
        }
    }
    Some((bytes, max_mtime))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);
    const MIB: u64 = 1 << 20;

    fn tmp() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("etiage-scan-{}-{}", std::process::id(), n))
    }

    fn write_file(path: &Path, bytes: u64) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![0u8; bytes as usize]).unwrap();
    }

    #[test]
    fn a_cargo_target_and_its_incremental_are_found() {
        let dir = tmp();
        let project = dir.join("p");
        write_file(&project.join("Cargo.toml"), 10);
        write_file(&project.join("target/debug/incremental/x"), 100);
        let cancel = AtomicBool::new(false);
        let scan = full_scan(std::slice::from_ref(&dir), &dir, &cancel);
        let target = scan
            .found
            .iter()
            .find(|item| item.kind == Kind::Target)
            .unwrap();
        assert_eq!(target.path, project.join("target"));
        assert_eq!(target.project, Some(project.clone()));
        let incremental = scan
            .found
            .iter()
            .find(|item| item.kind == Kind::Incremental)
            .unwrap();
        assert_eq!(incremental.path, project.join("target/debug/incremental"));
        assert_eq!(incremental.project, Some(project));
        assert!(!scan.partial);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_cancelled_scan_is_partial() {
        let dir = tmp();
        let project = dir.join("p");
        write_file(&project.join("Cargo.toml"), 10);
        write_file(&project.join("target/debug/x"), 100);
        let cancel = AtomicBool::new(true);
        let scan = full_scan(std::slice::from_ref(&dir), &dir, &cancel);
        assert!(
            scan.partial,
            "a cancelled scan must not be treated as complete"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_android_build_incremental_is_not_kept() {
        let dir = tmp();
        let project = dir.join("p");
        write_file(&project.join("Cargo.toml"), 10);
        write_file(
            &project.join("target/android/app/build/intermediates/incremental/x"),
            100,
        );
        let cancel = AtomicBool::new(false);
        let scan = full_scan(std::slice::from_ref(&dir), &dir, &cancel);
        assert!(scan.found.iter().any(|item| item.kind == Kind::Target));
        assert!(scan.found.iter().all(|item| item.kind != Kind::Incremental));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_target_directory_without_cargo_is_not_kept() {
        let dir = tmp();
        write_file(&dir.join("photos/target/debug/x"), 100);
        let cancel = AtomicBool::new(false);
        let scan = full_scan(std::slice::from_ref(&dir), &dir, &cancel);
        assert!(scan.found.is_empty(), "{:?}", scan.found);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_target_size_excludes_its_incremental() {
        let dir = tmp();
        let project = dir.join("p");
        write_file(&project.join("Cargo.toml"), 10);
        let incremental = project.join("target/debug/incremental");
        write_file(&incremental.join("x"), MIB);
        write_file(&project.join("target/release/y"), 2 * MIB);
        let cancel = AtomicBool::new(false);
        let (with_incremental, _) = measure(&project.join("target"), &[], &cancel).unwrap();
        let (without_incremental, _) = measure(
            &project.join("target"),
            std::slice::from_ref(&incremental),
            &cancel,
        )
        .unwrap();
        assert!(with_incremental >= 3 * MIB, "with = {with_incremental}");
        assert!(
            (2 * MIB..3 * MIB).contains(&without_incremental),
            "without = {without_incremental}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_missing_root_marks_the_scan_partial() {
        let dir = tmp();
        let healthy = dir.join("healthy");
        write_file(&healthy.join("p/Cargo.toml"), 10);
        write_file(&healthy.join("p/target/release/x"), 100);
        let cancel = AtomicBool::new(false);
        let scan = full_scan(&[dir.join("does-not-exist"), healthy], &dir, &cancel);
        assert!(scan.partial);
        assert_eq!(scan.found.len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_symlink_loop_does_not_block() {
        let dir = tmp();
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::os::unix::fs::symlink(dir.join("a"), dir.join("a/loop")).unwrap();
        let cancel = AtomicBool::new(false);
        // Finishes without panicking.
        let scan = full_scan(std::slice::from_ref(&dir), &dir, &cancel);
        assert!(scan.found.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_unreadable_directory_is_skipped() {
        let dir = tmp();
        let project = dir.join("p");
        write_file(&project.join("Cargo.toml"), 10);
        write_file(&project.join("target/release/x"), 100);
        let blocked = dir.join("blocked");
        std::fs::create_dir_all(&blocked).unwrap();
        std::fs::write(blocked.join("secret"), "x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        let cancel = AtomicBool::new(false);
        let scan = full_scan(std::slice::from_ref(&dir), &dir, &cancel);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(scan.partial);
        assert_eq!(scan.found.len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cancellation_stops_the_scan() {
        let dir = tmp();
        write_file(&dir.join("p/Cargo.toml"), 10);
        write_file(&dir.join("p/target/release/x"), 100);
        let cancel = AtomicBool::new(true);
        let scan = full_scan(std::slice::from_ref(&dir), &dir, &cancel);
        assert!(scan.found.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn tool_caches_are_looked_up_in_the_home_directory() {
        let dir = tmp();
        std::fs::create_dir_all(dir.join(".cache/uv")).unwrap();
        let cancel = AtomicBool::new(false);
        let scan = full_scan(&[dir.join("nothing")], &dir, &cancel);
        let cache = scan
            .found
            .iter()
            .find(|item| item.kind == Kind::ToolCache)
            .unwrap();
        assert_eq!(cache.path, dir.join(".cache/uv"));
        assert_eq!(cache.project, None);
        std::fs::remove_dir_all(&dir).ok();
    }
}
