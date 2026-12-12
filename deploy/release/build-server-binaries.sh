#!/usr/bin/env bash
# Builds the Linux server binaries of a Yappers release for THIS machine's CPU and writes them
# with the names the installers and Docker images expect, plus a SHA256SUMS over them:
#
#   hub-mailbox-linux-<arch>            iroh-relay-linux-<arch>
#   iroh-dns-server-linux-<arch>        hub-push-gateway-linux-<arch>
#   yappers-server-<arch>-unknown-linux-gnu      VERSION      hub-mailbox.service
#
# <arch> is x86_64 or aarch64. Run it once on each architecture (the release workflow's
# server-binaries job runs exactly this script on ubuntu-22.04 and ubuntu-22.04-arm); build on
# Ubuntu 22.04 or older when the binaries must run on Debian 12/13 and Ubuntu 22.04/24.04
# (they link glibc dynamically, so they need the glibc of the build machine or newer).
#
#   bash deploy/release/build-server-binaries.sh [--out DIR]     (default: ./server-assets)
#
# iroh-relay and iroh-dns-server are built with `cargo install --locked` at the iroh-relay
# version in Cargo.lock, which must equal IROH_SERVERS_VERSION in deploy/selfhost/relay-node.sh.
# Signing: yappers-server-<target>.sig is NOT made here. It needs the update signing key, which
# stays offline; sign each yappers-server binary with deploy/server/sign-release.py and upload
# the .sig files next to the binaries (deploy/server/README.md, "Signing a release").
set -Eeuo pipefail

HERE=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd -- "$HERE/../.." && pwd)
OUT=$PWD/server-assets

die() {
    printf 'build-server-binaries: %s\n' "$*" >&2
    exit 1
}

while (($#)); do
    case $1 in
        --out) OUT=${2:?--out needs a folder}; shift ;;
        --out=*) OUT=${1#*=} ;;
        -h | --help) sed -n '2,19p' "${BASH_SOURCE[0]}"; exit 0 ;;
        *) die "unknown option: $1" ;;
    esac
    shift
done

[[ $(uname -s) == Linux ]] || die "Linux binaries must be built on Linux"
case $(uname -m) in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) die "unsupported CPU $(uname -m); x86_64 or aarch64 needed" ;;
esac
target="$arch-unknown-linux-gnu"
for tool in cargo sha256sum awk; do
    command -v "$tool" >/dev/null 2>&1 || die "$tool is needed"
done

cd -- "$ROOT"
lock_version() {
    awk -v name="$1" '$0 == "name = \"" name "\"" { getline; gsub(/^version = "|"$/, ""); print; exit }' Cargo.lock
}
iroh=$(lock_version iroh-relay)
[[ -n $iroh ]] || die "Cargo.lock has no iroh-relay"
pinned=$(sed -n 's/^IROH_SERVERS_VERSION=//p' deploy/selfhost/relay-node.sh | head -n 1)
[[ $iroh == "$pinned" ]] ||
    die "Cargo.lock pins iroh-relay $iroh but deploy/selfhost/relay-node.sh says $pinned; update one of them"
version=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' apps/yappers-server/Cargo.toml | head -n 1)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || die "no version in apps/yappers-server/Cargo.toml"

mkdir -p -- "$OUT"
OUT=$(cd -- "$OUT" && pwd)
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

printf 'Building the %s server binaries for release %s (iroh-relay %s)\n' "$arch" "$version" "$iroh"

cargo install --locked --root "$work/iroh" --version "=$iroh" iroh-relay --features server
cargo install --locked --root "$work/iroh" --version "=$iroh" iroh-dns-server
# The workspace's own binaries from the tagged source. A source archive without .git needs
# .source-commit (desktop build.rs); a checkout does not.
if [[ ! -e .git && ! -f .source-commit ]]; then
    die "this source tree has neither .git nor .source-commit"
fi
CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$work/target} \
    cargo build --release --locked -p hub-mailbox -p hub-push-gateway -p yappers-server
release_dir=${CARGO_TARGET_DIR:-$work/target}/release

# Both Linux release runners check the actual binary, including transitive links.
linked=$(LC_ALL=C ldd "$release_dir/yappers-server") || die "cannot inspect yappers-server"
if grep -Eq 'not found|lib(asound|pulse|pipewire|jack|gtk|gdk|webkit|X11|wayland)' <<<"$linked"; then
    die "yappers-server has missing or desktop libraries: $linked"
fi

install -m 0755 "$release_dir/hub-mailbox" "$OUT/hub-mailbox-linux-$arch"
install -m 0755 "$work/iroh/bin/iroh-relay" "$OUT/iroh-relay-linux-$arch"
install -m 0755 "$work/iroh/bin/iroh-dns-server" "$OUT/iroh-dns-server-linux-$arch"
install -m 0755 "$release_dir/hub-push-gateway" "$OUT/hub-push-gateway-linux-$arch"
install -m 0755 "$release_dir/yappers-server" "$OUT/yappers-server-$target"
install -m 0644 deploy/systemd/hub-mailbox.service "$OUT/hub-mailbox.service"
printf '%s\n' "$version" >"$OUT/VERSION"

(
    cd -- "$OUT"
    files=(
        "hub-mailbox-linux-$arch" "iroh-relay-linux-$arch" "iroh-dns-server-linux-$arch"
        "hub-push-gateway-linux-$arch" "yappers-server-$target" hub-mailbox.service
    )
    sha256sum -- "${files[@]}" >SHA256SUMS
)
printf 'Wrote %s:\n' "$OUT"
cat -- "$OUT/SHA256SUMS"
printf 'Next: sign yappers-server-%s with deploy/server/sign-release.py (offline key) and upload the .sig.\n' "$target"
