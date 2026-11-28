#!/bin/sh
# Install yappers-server and, optionally, its systemd service.
#
# curl -fsSL https://github.com/yappersio/yappers-releases/releases/latest/download/install.sh | sh
# curl -fsSL https://github.com/yappersio/yappers-releases/releases/latest/download/install.sh | sudo sh -s -- --systemd --timer
set -eu

RELEASES_BASE='https://github.com/yappersio/yappers-releases/releases/latest/download'
UPDATE_PUBLIC_KEY='aQLkivKnkSRMANMAr2MIk+dQ8rTZwwOAdRgn1vw+DNI='

BINARY='yappers-server'
SERVICE='yappers-server.service'
UPDATE_SERVICE='yappers-server-update.service'
UPDATE_TIMER='yappers-server-update.timer'

with_systemd=0
with_timer=0

usage() {
    cat <<'EOF'
Install yappers-server.

Usage:
  curl -fsSL https://github.com/yappersio/yappers-releases/releases/latest/download/install.sh | sh
  curl -fsSL https://github.com/yappersio/yappers-releases/releases/latest/download/install.sh | sudo sh -s -- --systemd --timer

Options:
  --systemd   install and enable the systemd service (requires root)
  --timer     install the weekly update-check timer (implies --systemd)
  -h, --help  show this help
EOF
}

fail() {
    printf 'yappers-server install: %s\n' "$*" >&2
    exit 1
}

for argument in "$@"; do
    case "$argument" in
        --systemd) with_systemd=1 ;;
        --timer) with_timer=1 ;;
        -h|--help) usage; exit 0 ;;
        *) usage >&2; fail "unknown option: $argument" ;;
    esac
done

if [ "$with_timer" -eq 1 ]; then
    with_systemd=1
fi

case "$RELEASES_BASE" in
    *'{{'*) fail "RELEASES_BASE is still the release owner's placeholder" ;;
esac
case "$UPDATE_PUBLIC_KEY" in
    *'{{'*) fail "UPDATE_PUBLIC_KEY is still the release owner's placeholder" ;;
esac

operating_system=$(uname -s 2>/dev/null || true)
machine=$(uname -m 2>/dev/null || true)
case "$operating_system" in
    Linux) platform='unknown-linux-gnu' ;;
    Darwin) platform='apple-darwin' ;;
    *) fail "unsupported operating system: ${operating_system:-unknown}" ;;
esac
case "$machine" in
    x86_64|amd64) architecture='x86_64' ;;
    aarch64|arm64) architecture='aarch64' ;;
    *) fail "unsupported architecture: ${machine:-unknown}" ;;
esac

target="${architecture}-${platform}"
asset="${BINARY}-${target}"
base="${RELEASES_BASE%/}"

downloads=$(mktemp -d "${TMPDIR:-/tmp}/yappers-server-install.XXXXXX") \
    || fail "could not create a temporary directory"
staging=''
cleanup() {
    if [ -n "$staging" ]; then
        rm -f "$staging"
    fi
    rm -rf "$downloads"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

fetch() {
    curl -fsSL --proto '=https' --tlsv1.2 --retry 3 --retry-delay 2 \
        --connect-timeout 15 --max-filesize 209715200 \
        -o "$2" "$1" || fail "download failed: $1"
}

printf 'Reading release version...\n'
fetch "$base/VERSION" "$downloads/VERSION"
version=$(tr -d '\r\n' < "$downloads/VERSION")
version=${version#v}
case "$version" in
    ''|*[!0-9A-Za-z.+-]*) fail "release VERSION is missing or invalid" ;;
esac
printf 'Downloading %s %s for %s...\n' "$BINARY" "$version" "$target"
fetch "$base/$asset" "$downloads/$asset"
fetch "$base/$asset.sig" "$downloads/$asset.sig"

verify_with_openssl() {
    command -v openssl >/dev/null 2>&1 || return 2
    openssl_version=$(openssl version 2>/dev/null || true)
    case "$openssl_version" in
        'OpenSSL 3.'*|'OpenSSL 4.'*) ;;
        *) return 2 ;;
    esac

    public_key=$(printf '%s' "$UPDATE_PUBLIC_KEY" | tr -d '\r\n')
    {
        printf '%s\n' '-----BEGIN PUBLIC KEY-----'
        printf 'MCowBQYDK2VwAyEA%s\n' "$public_key" | fold -w 64
        printf '%s\n' '-----END PUBLIC KEY-----'
    } > "$downloads/update-key.pem" || fail "could not write the update public key"

    tr -d '\r\n' < "$downloads/$asset.sig" \
        | openssl base64 -d -A -out "$downloads/$asset.sig.bin" 2>/dev/null \
        || fail "could not decode $asset.sig"
    openssl dgst -sha256 -binary -out "$downloads/$asset.sha256" "$downloads/$asset" \
        >/dev/null 2>&1 || fail "could not hash $asset"
    # Releases sign: prefix || version || target || SHA-256 digest.
    {
        printf 'yappers-server-update-v1\n'
        printf '%s\n' "$version"
        printf '%s\n' "$target"
        cat "$downloads/$asset.sha256"
    } > "$downloads/$asset.message" || fail "could not build the signed message"
    openssl pkeyutl -verify -pubin -inkey "$downloads/update-key.pem" -rawin \
        -in "$downloads/$asset.message" -sigfile "$downloads/$asset.sig.bin" \
        >/dev/null 2>&1 || fail "signature verification failed for $asset"
}

if verify_with_openssl; then
    printf 'Signature verified.\n'
else
    verification_status=$?
    if [ "$verification_status" -ne 2 ]; then
        exit "$verification_status"
    fi
    printf '%s\n' \
        'OpenSSL 3 is not available: skipping installer-side verification.' \
        'The first "yappers-server update --check" verifies signatures before any update is installed.' >&2
fi

if [ "$(id -u)" -eq 0 ]; then
    install_dir='/usr/local/bin'
else
    install_dir="${HOME:?HOME is not set}/.local/bin"
fi
mkdir -p "$install_dir" || fail "could not create $install_dir"
# The self-host relay and mailbox admin tool used this name before it became yappers-relay.
if [ -f "$install_dir/$BINARY" ] && head -c 2 "$install_dir/$BINARY" | grep -q '#!'; then
    fail "$install_dir/$BINARY is the old relay admin script. Re-run the self-host installer (it installs yappers-relay), remove $install_dir/$BINARY, then run this again"
fi
staging="$install_dir/.${BINARY}.$$"
cp "$downloads/$asset" "$staging" || fail "could not stage $install_dir/$BINARY"
chmod 0755 "$staging" || fail "could not make $staging executable"
mv -f "$staging" "$install_dir/$BINARY" || fail "could not install $install_dir/$BINARY"
staging=''
printf 'Installed %s/%s\n' "$install_dir" "$BINARY"
case ":${PATH}:" in
    *":$install_dir:"*) ;;
    *) printf 'Add %s to PATH before running %s.\n' "$install_dir" "$BINARY" ;;
esac

if [ "$with_systemd" -eq 1 ]; then
    [ "$(id -u)" -eq 0 ] || fail "--systemd requires root"
    command -v systemctl >/dev/null 2>&1 || fail "--systemd requires systemctl"

    if ! getent group yappers >/dev/null 2>&1; then
        groupadd --system yappers || fail "could not create the yappers group"
    fi
    if ! id -u yappers >/dev/null 2>&1; then
        useradd --system --gid yappers --home-dir /var/lib/yappers-server \
            --shell /usr/sbin/nologin yappers \
            || fail "could not create the yappers user"
    fi
    # Each bot's script runs as one of these users, its own: it reads its package and nothing
    # of the server's or another bot's. 32 bots; add yappers-bot-33 and on for more.
    n=1
    while [ "$n" -le 32 ]; do
        if ! id -u "yappers-bot-$n" >/dev/null 2>&1; then
            useradd --system --user-group --no-create-home --home-dir /nonexistent \
                --shell /usr/sbin/nologin "yappers-bot-$n" \
                || fail "could not create the yappers-bot-$n user"
        fi
        n=$((n + 1))
    done
    install -d -m 0711 -o yappers -g yappers /var/lib/yappers-server \
        || fail "could not create /var/lib/yappers-server"
    install -d -m 0700 -o yappers -g yappers /var/lib/yappers-server/config \
        || fail "could not create /var/lib/yappers-server/config"
    install -d -m 0711 -o yappers -g yappers /var/lib/yappers-server/data \
        || fail "could not create /var/lib/yappers-server/data"

    fetch "$base/$SERVICE" "$downloads/$SERVICE"
    install -m 0644 "$downloads/$SERVICE" "/etc/systemd/system/$SERVICE" \
        || fail "could not install $SERVICE"
    systemctl daemon-reload || fail "systemctl daemon-reload failed"
    systemctl enable "$SERVICE" || fail "could not enable $SERVICE"
    printf 'Enabled %s. Create the account, then start it:
  sudo -u yappers env YAPPERS_SERVER_CONFIG_DIR=/var/lib/yappers-server/config YAPPERS_SERVER_DATA_DIR=/var/lib/yappers-server/data %s init
  sudo systemctl start %s
' "$SERVICE" "$BINARY" "$SERVICE"

    if [ "$with_timer" -eq 1 ]; then
        fetch "$base/$UPDATE_SERVICE" "$downloads/$UPDATE_SERVICE"
        fetch "$base/$UPDATE_TIMER" "$downloads/$UPDATE_TIMER"
        install -m 0644 "$downloads/$UPDATE_SERVICE" "/etc/systemd/system/$UPDATE_SERVICE" \
            || fail "could not install $UPDATE_SERVICE"
        install -m 0644 "$downloads/$UPDATE_TIMER" "/etc/systemd/system/$UPDATE_TIMER" \
            || fail "could not install $UPDATE_TIMER"
        systemctl daemon-reload || fail "systemctl daemon-reload failed"
        systemctl enable --now "$UPDATE_TIMER" || fail "could not enable $UPDATE_TIMER"
        printf 'Enabled %s (weekly update check).\n' "$UPDATE_TIMER"
    fi
fi
