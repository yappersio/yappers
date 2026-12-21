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
done < testdata/wire/golden-vectors.txt

error_seed_count=0
while IFS='|' read -r name _decoder _expected input; do
    [[ -z "$name" || "$name" == \#* ]] && continue
    [[ "$name" =~ ^[A-Z0-9_]+$ ]] || { echo "invalid error vector name: $name" >&2; exit 1; }
    case "$input" in
        hex:*)
            printf '%s\n' "$input" > "$smoke_corpus/ERROR_$name"
            ;;
        repeat:*)
            IFS=':' read -r _kind byte length <<< "$input"
            [[ "$byte" == "00" && "$length" =~ ^[1-9][0-9]*$ ]] || {
                echo "unsupported repeat fixture: $input" >&2
                exit 1
            }
            dd if=/dev/zero of="$smoke_corpus/ERROR_$name" bs="$length" count=1 status=none
            ;;
        *)
            echo "unknown error vector input: $input" >&2
            exit 1
            ;;
    esac
    ((error_seed_count += 1))
done < testdata/wire/error-vectors.txt

[[ "$error_seed_count" -eq 17 ]] || { echo "expected 17 error seeds, got $error_seed_count" >&2; exit 1; }

cargo "+$toolchain" metadata --manifest-path fuzz/Cargo.toml --format-version 1 --locked >/dev/null
# As in fuzz-corpus.sh: less memory, and one build for both.
units=(--codegen-units 16)
cargo "+$toolchain" fuzz build wire_decode --fuzz-dir fuzz "${units[@]}"
cargo "+$toolchain" fuzz run wire_decode "$smoke_corpus" fuzz/corpus/wire_decode --fuzz-dir fuzz "${units[@]}" -- \
    -runs=512 -max_len=1048576 -timeout=5
