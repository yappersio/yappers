#!/usr/bin/env bash
# The shipping desktop build never enables hub-app's `test-hooks` feature (it moves the deadhand's
# clock). hub-desktop's dev-dependencies enable it for its tests, including `cargo test --release`,
# so no compile-time guard can tell the two apart: this reads the normal (non-dev) dependency graph
# alone, which is what `cargo build`/`tauri build` link. Extra arguments go to `cargo tree`
# (e.g. `--offline --target x86_64-pc-windows-msvc`).
set -euo pipefail
cd "$(dirname "$0")/.."
tree=$(cargo tree --locked -p hub-desktop -e normal,features "$@")
if grep -q 'hub-app feature "test-hooks"' <<<"$tree"; then
  echo "error: hub-desktop's normal dependency graph enables hub-app's test-hooks feature" >&2
  exit 1
fi
echo "ok: hub-desktop's shipping build does not enable hub-app's test-hooks feature"
