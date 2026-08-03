#!/usr/bin/env bash
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd -- "$script_dir/.." && pwd)
cd "$repo_root"

run_step() {
    local name=$1
    shift
    printf '==> %s\n' "$name"
    "$@"
}

run_step format cargo fmt --all -- --check
run_step check cargo check --workspace --locked
run_step clippy cargo clippy --workspace --all-targets --locked -- -D warnings
run_step test cargo test --workspace --locked
run_step docs "$script_dir/docs-checks.sh"
