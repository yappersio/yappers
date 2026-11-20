#!/usr/bin/env bash
# Builds the desktop Tauri app on macOS and Linux.
# macOS needs Xcode Command Line Tools.
# Linux needs the Tauri system dependencies first (Debian/Ubuntu names):
#   libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libssl-dev
#   libayatana-appindicator3-dev (tray)
# Linux voice audio (plan slice V7) also needs ALSA headers and pkg-config,
# to build cpal's alsa-sys bindings:
#   Debian/Ubuntu: libasound2-dev pkg-config
#   Arch: alsa-lib pkgconf
# AppImage output also needs FUSE.
# Override bundle targets with HUB_BUNDLE_TARGETS (macOS: app,dmg / Linux: appimage,deb,rpm).
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd -- "$script_dir/.." && pwd)
desktop_dir="$repo_root/apps/desktop"

mode="release"
web_only=0
no_bundle=0

usage() {
    cat <<'EOF'
usage: build-desktop.sh [--debug] [--web-only] [--no-bundle]

  --debug      build the debug profile instead of release
  --web-only   build only the frontend bundle (tsc + vite)
  --no-bundle  build the binary without producing installers
EOF
}

for arg in "$@"; do
    case "$arg" in
    --debug) mode="debug" ;;
    --web-only) web_only=1 ;;
    --no-bundle) no_bundle=1 ;;
    -h | --help)
        usage
        exit 0
        ;;
    *)
        echo "unknown argument: $arg" >&2
        usage >&2
        exit 2
        ;;
    esac
done

os="$(uname -s)"
case "$os" in
Darwin) default_bundles="app,dmg" ;;
Linux) default_bundles="appimage" ;;
*)
    echo "unsupported platform: $os" >&2
    exit 2
    ;;
esac
bundles="${HUB_BUNDLE_TARGETS:-$default_bundles}"

# Repo rule: cap compile/link work at two jobs unless the caller already set a value.
: "${CARGO_BUILD_JOBS:=2}"
export CARGO_BUILD_JOBS

cd "$desktop_dir"

run_step() {
    local name=$1
    shift
    printf '==> %s\n' "$name"
    "$@"
}

if [ ! -d node_modules ]; then
    run_step "npm ci" npm ci
fi

if [ "$web_only" -eq 1 ]; then
    run_step "build:web" npm run build:web
    echo "frontend bundle: $desktop_dir/dist"
    exit 0
fi

tauri_args=()
if [ "$mode" = "debug" ]; then
    tauri_args+=("--debug")
fi
if [ "$no_bundle" -eq 1 ]; then
    tauri_args+=("--no-bundle")
else
    # tauri.conf.json pins bundle.targets to the Windows-only "nsis"; pass
    # platform targets explicitly so this build produces installers.
    tauri_args+=("--bundles" "$bundles")
fi

run_step "tauri build ($mode, CARGO_BUILD_JOBS=$CARGO_BUILD_JOBS)" \
    npm run build -- ${tauri_args[@]+"${tauri_args[@]}"}

binary="$repo_root/target/$mode/yappers"
if grep -a -q "YAPPERS_UPDATER_GATE_FIXTURE_V1" "$binary"; then
    echo "refusing a release artifact that contains the updater gate fixture marker: $binary" >&2
    exit 1
fi
echo "binary: $binary"
if [ "$no_bundle" -eq 0 ]; then
    find "$repo_root/target/$mode/bundle" -maxdepth 2 \
        \( -name '*.dmg' -o -name '*.AppImage' -o -name '*.app' \) -print
fi
