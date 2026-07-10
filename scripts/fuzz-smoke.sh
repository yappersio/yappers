#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
toolchain="nightly-2026-07-10"
smoke_corpus="$(mktemp -d)"

trap 'rm -rf "$smoke_corpus"' EXIT

cd "$repo_root"

while IFS='=' read -r name hex; do
    [[ -z "$name" || "$name" == \#* ]] && continue
    [[ "$name" =~ ^[A-Z0-9_]+$ ]] || { echo "invalid golden vector name: $name" >&2; exit 1; }
    printf 'hex:%s\n' "$hex" > "$smoke_corpus/$name"
done < testdata/wire-v1/golden-vectors.txt

while IFS='|' read -r name _decoder _expected input; do
    [[ -z "$name" || "$name" == \#* || "$input" != hex:* ]] && continue
    [[ "$name" =~ ^[A-Z0-9_]+$ ]] || { echo "invalid error vector name: $name" >&2; exit 1; }
    printf '%s\n' "$input" > "$smoke_corpus/ERROR_$name"
done < testdata/wire-v1/error-vectors.txt

cargo "+$toolchain" fuzz build wire_decode --fuzz-dir fuzz
cargo "+$toolchain" fuzz run wire_decode "$smoke_corpus" fuzz/corpus/wire_decode --fuzz-dir fuzz -- \
    -runs=512 -max_len=1048576 -timeout=5
