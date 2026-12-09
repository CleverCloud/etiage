#!/bin/sh
# Checks the whole workspace: format, clippy, tests.
# Must exit 0 before every commit.
set -e
cd "$(dirname "$0")/.."
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
