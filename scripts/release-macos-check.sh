#!/usr/bin/env bash
# Checks the macOS release bundles on the Mac that built them: Developer ID signature, hardened
# runtime, notarization, stapled ticket, version and source commit, for the app itself, the app
# in the updater archive and the app in the dmg.
#   APPLE_SIGNING_IDENTITY=... APPLE_TEAM_ID=... \
#     bash scripts/release-macos-check.sh BUNDLE_DIR VERSION COMMIT
set -euo pipefail

bundle=$(cd -- "${1:?bundle folder}" && pwd)
version=${2:?version}
commit=${3:?source commit}
: "${APPLE_SIGNING_IDENTITY:?}" "${APPLE_TEAM_ID:?}"
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
identifier=$(node -p 'require("./apps/desktop/src-tauri/tauri.macos-beta.conf.json").identifier')

work=$(mktemp -d)
cleanup() {
    hdiutil detach "$work/dmg" -force -quiet 2>/dev/null || true
    rm -rf -- "$work"
}
trap cleanup EXIT

die() {
    printf '::error::%s\n' "$*"
    exit 1
}

check_app() {
    local name=$1 app=$2 signature assessment found
    [[ -d $app ]] || die "$name: no app at $app"
    codesign --verify --deep --strict "$app" || die "$name: the code signature is not valid"
    signature=$(codesign -dv --verbose=4 "$app" 2>&1)
    for line in "Authority=$APPLE_SIGNING_IDENTITY" "TeamIdentifier=$APPLE_TEAM_ID" "Identifier=$identifier"; do
        grep -qxF -- "$line" <<<"$signature" || die "$name: codesign does not report $line"
    done
    grep -qE 'flags=0x[0-9a-f]+\([^)]*runtime' <<<"$signature" || die "$name: no hardened runtime"
    xcrun stapler validate "$app" || die "$name: no stapled notarization ticket"
    assessment=$(spctl -a -vv "$app" 2>&1) || die "$name: Gatekeeper refuses it: $assessment"
    grep -qxF 'source=Notarized Developer ID' <<<"$assessment" || die "$name: not notarized: $assessment"
    found=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")
    [[ $found == "$version" ]] || die "$name: version $found, not $version"
    LC_ALL=C grep -qaF -- "$commit" "$app/Contents/MacOS/yappers" || die "$name: not built from $commit"
    printf 'ok: %s is signed, notarized, stapled and built from %s\n' "$name" "$commit"
}

check_app "the app" "$bundle/macos/Yappers.app"

mkdir "$work/updater" "$work/dmg"
tar -xzf "$bundle/macos/Yappers.app.tar.gz" -C "$work/updater"
check_app "the updater archive" "$work/updater/Yappers.app"

# The dmg shows the terms first; attaching it waits for this answer.
printf 'Y\n' | PAGER=cat hdiutil attach "$bundle/dmg/Yappers_${version}_aarch64.dmg" \
    -nobrowse -readonly -mountpoint "$work/dmg" >/dev/null
check_app "the dmg" "$work/dmg/Yappers.app"
