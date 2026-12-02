#!/bin/sh
# Build-time helper for the Dockerfiles: downloads one Yappers release binary and verifies it
# the way deploy/selfhost/install.sh (checksums) and deploy/server/install.sh (signature) do.
#
#   fetch-release.sh sums NAME DEST    NAME-linux-<arch> from the release, checked against its
#                                      SHA256SUMS (hub-mailbox, iroh-relay, hub-push-gateway)
#   fetch-release.sh signed DEST       yappers-server-<arch>-unknown-linux-gnu, checked against
#                                      its .sig with the update public key (needs OpenSSL 3)
#
# Environment: VERSION (release tag such as v0.0.2), TARGETARCH (amd64 or arm64, set by
# buildx) and optionally RELEASES_REPO. The default below is the one place the Docker images
# name the public releases repository; keep it equal to RELEASES_REPO in deploy/selfhost/install.sh.
set -eu

RELEASES_REPO=${RELEASES_REPO:-yappersio/yappers-releases}
# Same key as UPDATE_PUBLIC_KEY in deploy/server/install.sh (a public key).
UPDATE_PUBLIC_KEY='aQLkivKnkSRMANMAr2MIk+dQ8rTZwwOAdRgn1vw+DNI='

fail() {
    echo "fetch-release: $*" >&2
    exit 1
}

fetch() {
    curl --proto '=https' --tlsv1.2 -fsSL --retry 3 --retry-delay 2 --connect-timeout 15 \
        --max-filesize 209715200 -o "$2" "$1" || fail "download failed: $1"
}

: "${VERSION:?pass --build-arg VERSION=<release tag, for example v0.0.2>}"
printf '%s\n' "$VERSION" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$' ||
    fail "VERSION '$VERSION' is no release tag such as v0.0.2"
printf '%s\n' "$RELEASES_REPO" | grep -Eq '^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$' ||
    fail "RELEASES_REPO '$RELEASES_REPO' is no owner/name"
case ${TARGETARCH:-} in
    amd64) arch=x86_64 ;;
    arm64) arch=aarch64 ;;
    *) fail "unsupported TARGETARCH '${TARGETARCH:-}'; linux/amd64 or linux/arm64 needed" ;;
esac

base="https://github.com/$RELEASES_REPO/releases/download/$VERSION"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

case ${1:-} in
    sums)
        name=${2:?usage: fetch-release.sh sums NAME DEST}
        dest=${3:?usage: fetch-release.sh sums NAME DEST}
        asset="$name-linux-$arch"
        fetch "$base/SHA256SUMS" "$work/SHA256SUMS"
        expected=$(awk -v name="$asset" '$2 == name || $2 == "*" name { print $1 }' "$work/SHA256SUMS")
        printf '%s\n' "$expected" | grep -Eq '^[0-9a-f]{64}$' ||
            fail "release $VERSION lists no checksum for $asset"
        fetch "$base/$asset" "$work/$asset"
        actual=$(sha256sum "$work/$asset" | awk '{ print $1 }')
        [ "$actual" = "$expected" ] ||
            fail "$asset of release $VERSION does not match its checksum"
        install -D -m 0755 "$work/$asset" "$dest"
        ;;
    signed)
        dest=${2:?usage: fetch-release.sh signed DEST}
        target="$arch-unknown-linux-gnu"
        asset="yappers-server-$target"
        command -v openssl >/dev/null 2>&1 || fail "OpenSSL 3 is needed to verify $asset"
        case $(openssl version) in
            'OpenSSL 3.'* | 'OpenSSL 4.'*) ;;
            *) fail "OpenSSL 3 is needed to verify $asset" ;;
        esac
        fetch "$base/VERSION" "$work/VERSION"
        version=$(tr -d '\r\n' <"$work/VERSION")
        version=${version#v}
        case $version in
            '' | *[!0-9A-Za-z.+-]*) fail "release VERSION file is missing or invalid" ;;
        esac
        fetch "$base/$asset" "$work/$asset"
        fetch "$base/$asset.sig" "$work/$asset.sig"
        {
            printf '%s\n' '-----BEGIN PUBLIC KEY-----'
            printf 'MCowBQYDK2VwAyEA%s\n' "$UPDATE_PUBLIC_KEY" | fold -w 64
            printf '%s\n' '-----END PUBLIC KEY-----'
        } >"$work/key.pem"
        tr -d '\r\n' <"$work/$asset.sig" | openssl base64 -d -A -out "$work/sig.bin" 2>/dev/null ||
            fail "could not decode $asset.sig"
        openssl dgst -sha256 -binary -out "$work/digest" "$work/$asset" >/dev/null 2>&1 ||
            fail "could not hash $asset"
        # The same signed message deploy/server/install.sh builds.
        {
            printf 'yappers-server-update-v1\n'
            printf '%s\n' "$version"
            printf '%s\n' "$target"
            cat "$work/digest"
        } >"$work/message"
        openssl pkeyutl -verify -pubin -inkey "$work/key.pem" -rawin \
            -in "$work/message" -sigfile "$work/sig.bin" >/dev/null 2>&1 ||
            fail "signature verification failed for $asset"
        install -D -m 0755 "$work/$asset" "$dest"
        ;;
    *) fail "usage: fetch-release.sh sums NAME DEST | signed DEST" ;;
esac
