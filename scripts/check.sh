#!/usr/bin/env bash
set -euo pipefail

# Harness builds (the workspace check and `swarm`) compile yappers-swarm's
# swarm-hooks into hub-desktop; the desktop build guard requires this marker.
export HUB_SWARM_HOOKS_BUILD=1

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd -- "$script_dir/.." && pwd)
cd "$repo_root"

selection=workspace
plan=false
for argument in "$@"; do
    case "$argument" in
        workspace|product|swarm|scale-lab) selection=$argument ;;
        --plan) plan=true ;;
        *) printf 'Usage: %s [workspace|product|swarm|scale-lab] [--plan]\n' "$0" >&2; exit 2 ;;
    esac
done
case "$selection" in
    workspace) selection_args=(--workspace) ;;
    product) selection_args=(-p hub-desktop) ;;
    swarm) selection_args=(-p yappers-swarm) ;;
    scale-lab) selection_args=(-p hub-scale-lab) ;;
esac

run_step() {
    local name=$1
    shift
    printf '==> %s\n' "$name"
    if "$plan"; then
        printf '%q ' "$@"
        printf '\n'
        return
    fi
    "$@"
}

run_step format cargo fmt --all -- --check
run_step check cargo check "${selection_args[@]}" --locked
run_step clippy cargo clippy "${selection_args[@]}" --all-targets --locked -- -D warnings
run_step test cargo test "${selection_args[@]}" --locked
run_step docs "$script_dir/docs-checks.sh"
