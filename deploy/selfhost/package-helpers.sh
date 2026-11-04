#!/usr/bin/env bash
# Package the root helpers from this checkout alongside the release's other assets.
# Existing binary checksum entries are preserved; helper entries are replaced.
set -Eeuo pipefail
HERE=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
OUT=${1:?usage: package-helpers.sh RELEASE_ASSET_DIRECTORY}
mkdir -p -- "$OUT"
for name in install.sh uninstall.sh time-sync.sh relay-node.sh yappers-server; do
    bash -n "$HERE/$name"
    cp -- "$HERE/$name" "$OUT/selfhost-$name"
done
(
    cd -- "$OUT"
    if [[ -f SHA256SUMS ]]; then
        awk '$2 !~ /^\*?selfhost-(install.sh|uninstall.sh|time-sync.sh|relay-node.sh|yappers-server)$/ {print}' SHA256SUMS >SHA256SUMS.next
    else
        : >SHA256SUMS.next
    fi
    sha256sum selfhost-install.sh selfhost-uninstall.sh selfhost-time-sync.sh selfhost-relay-node.sh selfhost-yappers-server >>SHA256SUMS.next
    mv -- SHA256SUMS.next SHA256SUMS
)
