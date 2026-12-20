#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")"
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked
python3 tests/acceptance.py "${CARGO_TARGET_DIR:-target}/debug/jsonhush"
