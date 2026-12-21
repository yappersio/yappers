#!/usr/bin/env bash
# Builds every fuzz target and runs each once over its committed seed corpus with
# -runs=0: libFuzzer executes every seed and stops, mutating nothing. A regression
# check of the targets and their seeds, not a fuzzing campaign (fuzz/README.md).
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

toolchain="$(sed -n 's/^channel = "\(.*\)"$/\1/p' fuzz/rust-toolchain.toml)"
[[ -n "$toolchain" ]] || { echo "no channel in fuzz/rust-toolchain.toml" >&2; exit 1; }

# cargo-fuzz compiles a crate as one unit by default, which costs hub-core twice the memory (5.6 GB,
# on a CI runner that has 8). Every call takes the same number, or the targets build again.
units=(--codegen-units 16)

cargo "+$toolchain" metadata --manifest-path fuzz/Cargo.toml --format-version 1 --locked >/dev/null
cargo "+$toolchain" fuzz build --fuzz-dir fuzz "${units[@]}"

mapfile -t targets < <(cargo "+$toolchain" fuzz list --fuzz-dir fuzz)
[[ "${#targets[@]}" -gt 0 ]] || { echo "no fuzz targets listed" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

for target in "${targets[@]}"; do
    corpus="fuzz/corpus/$target"
    [[ -d "$corpus" ]] || { echo "fuzz target $target has no corpus at $corpus" >&2; exit 1; }
    # A copy, so libFuzzer never writes into the committed corpus.
    rm -rf "$work/corpus"
    cp -R "$corpus" "$work/corpus"
    echo "== $target: $(find "$work/corpus" -type f | wc -l) seeds"
    cargo "+$toolchain" fuzz run "$target" "$work/corpus" --fuzz-dir fuzz "${units[@]}" -- -runs=0
done

echo "ran ${#targets[@]} fuzz targets over their corpora"
