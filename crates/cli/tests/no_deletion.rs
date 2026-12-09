//! Requirement guard: no file-deletion call exists outside etiage's own
//! history purge.
//!
//! Production code under `crates/*/src/**/*.rs` is scanned. `#[cfg(test)]`
//! modules are excluded: tests clean up their temporary directories.

use std::path::{Path, PathBuf};

fn source_files(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            source_files(&path, out);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn no_deletion_outside_history() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let crates = workspace.join("crates");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&crates).unwrap().flatten() {
        let src = entry.path().join("src");
        if src.is_dir() {
            source_files(&src, &mut files);
        }
    }
    assert!(!files.is_empty());
    let history = workspace.join("crates/sondes/src/history.rs");
    let needles = ["remove_file", "remove_dir", "unlink", "rmdir", "\"rm\""];
    for file in files {
        let contents = std::fs::read_to_string(&file).unwrap();
        // Production code only: tests may delete their temp directories.
        let production = match contents.find("#[cfg(test)]") {
            Some(index) => &contents[..index],
            None => &contents[..],
        };
        for needle in needles {
            if production.contains(needle) && file != history {
                panic!(
                    "{} contains \"{needle}\" outside history.rs",
                    file.display()
                );
            }
        }
    }
    // The history purge is the one allowed deletion, and it must stay.
    let history_source = std::fs::read_to_string(&history).unwrap();
    assert!(history_source.contains("remove_file"));
}
