#!/bin/sh
# Vérifie tout l'espace de travail : format, clippy, tests.
# Doit sortir 0 avant chaque commit.
set -e
cd "$(dirname "$0")/.."
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
