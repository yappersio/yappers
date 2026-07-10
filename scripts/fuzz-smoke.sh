#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
toolchain="nightly-2026-07-10"
smoke_corpus="$(mktemp -d)"

trap 'rm -rf "$smoke_corpus"' EXIT

cd "$repo_root"
cargo "+$toolchain" fuzz build wire_decode --fuzz-dir fuzz
cargo "+$toolchain" fuzz run wire_decode "$smoke_corpus" fuzz/corpus/wire_decode --fuzz-dir fuzz -- \
    -runs=256 -max_len=1048576 -timeout=5
