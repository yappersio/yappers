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
skip_verify=0
install_deps=0

usage() {
    cat <<'EOF'
Install yappers-server.

Usage:
  curl -fsSL https://github.com/yappersio/yappers-releases/releases/latest/download/install.sh | sh
  curl -fsSL https://github.com/yappersio/yappers-releases/releases/latest/download/install.sh | sudo sh -s -- --systemd --timer

Options:
  --systemd     install and enable the systemd service (requires root)
  --timer       install the weekly update-check timer (implies --systemd)
  --install-deps  install missing Linux runtime packages without prompting
  --no-verify   install without checking the release signature (when OpenSSL 3 is missing;
                not recommended)
  -h, --help    show this help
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
        --install-deps) install_deps=1 ;;
        --no-verify) skip_verify=1 ;;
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

# The systemd units ship inside this script, so the script is the only file a --systemd install
# trusts besides the signed binary: nothing unverified is fetched and run as root.
write_service() {
    cat <<'UNIT'
[Unit]
Description=Yappers server (mirror and bots)
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=yappers
Group=yappers
# Config (server.key, the control socket) and data (each bot's encrypted account and package)
# stay apart. The config folder is the server user's only (0700).
Environment=YAPPERS_SERVER_CONFIG_DIR=/var/lib/yappers-server/config
Environment=YAPPERS_SERVER_DATA_DIR=/var/lib/yappers-server/data
# The key reaches the server as a credential only this service reads, not as a path a script
# could find.
LoadCredential=server-key:/var/lib/yappers-server/config/server.key
Environment=YAPPERS_SERVER_KEY_FILE=%d/server-key
# Each bot's script runs as its own low-privilege user (yappers-bot-1, -2, ...), which cannot
# read the key, the control socket, the accounts or another bot's script and files. The server
# needs CAP_SETUID/CAP_SETGID to switch to it, CAP_CHOWN to give a bot's package and temporary
# folder to that user and take it back before clearing it, and CAP_KILL to stop the scripts and
# every process they forked; a script itself starts with none. CAP_DAC_OVERRIDE is deliberately
# not granted (R7-5).
Environment=YAPPERS_SERVER_SCRIPT_USER=yappers-bot
AmbientCapabilities=CAP_SETUID CAP_SETGID CAP_CHOWN CAP_KILL
CapabilityBoundingSet=CAP_SETUID CAP_SETGID CAP_CHOWN CAP_KILL
# Defence in depth if a future path needs to read outside the data folder.
InaccessiblePaths=/etc/shadow /root /home
StateDirectory=yappers-server
# Passable (not listable) so the scripts' user reaches its package; config and accounts stay 0700.
StateDirectoryMode=0711
ExecStart=/usr/local/bin/yappers-server run
Restart=on-failure
RestartSec=5s
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/var/lib/yappers-server

[Install]
WantedBy=multi-user.target
UNIT
}

write_update_service() {
    cat <<'UNIT'
[Unit]
Description=Check for a Yappers server update
After=network-online.target
Wants=network-online.target

[Service]
Type=oneshot
User=yappers
Group=yappers
# Reports only. Installing an update stays an operator's `sudo yappers-server update`.
ExecStart=/usr/local/bin/yappers-server update --check
UNIT
}

write_update_timer() {
    cat <<'UNIT'
[Unit]
Description=Weekly Yappers server update check

[Timer]
OnCalendar=weekly
Persistent=true
RandomizedDelaySec=1h

[Install]
WantedBy=timers.target
UNIT
}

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

verification_status=0
verify_with_openssl || verification_status=$?
case "$verification_status" in
    0) printf 'Signature verified.\n' ;;
    2)
        # Fail closed: an unverified binary is installed only when the operator asks for it.
        [ "$skip_verify" -eq 1 ] \
            || fail "OpenSSL 3 is needed to verify $asset; install it (or pass --no-verify to install unverified)"
        printf '%s\n' 'OpenSSL 3 is not available: installing WITHOUT checking the signature (--no-verify).' >&2
        ;;
    *) exit "$verification_status" ;;
esac

uid=$(id -u)

# Map only known runtime dependencies to packages. Never pass loader
# diagnostics as arguments to a privileged package manager.
runtime_package() {
    # Columns: apt-get, dnf, pacman, zypper, apk.
    case "$2" in
        ldd)            set -- "$1" libc-bin glibc-common glibc glibc-tools musl-utils ;;
        libgcc_s.so.1)  set -- "$1" libgcc-s1 libgcc libgcc libgcc_s1 libgcc ;;
        libstdc++.so.6) set -- "$1" libstdc++6 libstdc++ libstdc++ libstdc++6 libstdc++ ;;
        libc.so.6|libm.so.6|libdl.so.2|librt.so.1|libpthread.so.0|ld-linux-*.so.*)
                       set -- "$1" libc6 glibc glibc glibc gcompat ;;
        *) fail "missing $2; no known $1 package for this library" ;;
    esac
    case "$1" in
        apt-get) echo "$2" ;;
        dnf)     echo "$3" ;;
        pacman)  echo "$4" ;;
        zypper)  echo "$5" ;;
        apk)     echo "$6" ;;
    esac
}

install_missing() {
    manager=''
    for candidate in apt-get dnf pacman zypper apk; do
        if command -v "$candidate" >/dev/null 2>&1; then
            manager=$candidate
            break
        fi
    done
    [ -n "$manager" ] || fail "missing $*; need apt-get, dnf, pacman, zypper or apk"
    packages=''
    for library do
        package=$(runtime_package "$manager" "$library") || exit 1
        case " $packages " in
            *" $package "*) ;;
            *) packages="$packages $package" ;;
        esac
    done
    printf 'Missing system packages:%s\n' "$packages" >&2
    # Only literal package names from runtime_package are split here.
    case "$manager" in
        apt-get) set -- apt-get install -y $packages ;;
        dnf)     set -- dnf install -y $packages ;;
        pacman)  set -- pacman -S --needed --noconfirm $packages ;;
        zypper)  set -- zypper --non-interactive install $packages ;;
        apk)     set -- apk add $packages ;;
    esac
    if [ "$uid" -ne 0 ]; then
        if [ "$install_deps" -eq 1 ]; then set -- sudo -n "$@"; else set -- sudo "$@"; fi
    fi
    if [ "$install_deps" -eq 0 ]; then
        answer=''
        printf 'Install the missing packages? [y/N] ' >&2
        if [ -t 0 ]; then
            IFS= read -r answer || answer=''
        elif ( : </dev/tty ) 2>/dev/null; then
            IFS= read -r answer </dev/tty || answer=''
        else
            printf '\nNo terminal available. Use --install-deps for unattended installation.\n' >&2
        fi
        case "$answer" in
            y|Y|yes|Yes|YES) ;;
            *) fail "stopped. Run: $*" ;;
        esac
    fi
    "$@" </dev/null || fail "package installation failed: $*"
}

check_linux_runtime() {
    command -v ldd >/dev/null 2>&1 || install_missing ldd
    # musl's ldd can resolve libc through musl even if the GNU loader is absent.
    case "$architecture" in
        x86_64) loader=/lib64/ld-linux-x86-64.so.2 ;;
        aarch64) loader=/lib/ld-linux-aarch64.so.1 ;;
    esac
    for pass in first recheck; do
        status=0
        linked=$(LC_ALL=C ldd "$downloads/$asset" 2>&1) || status=$?
        missing=$(printf '%s\n' "$linked" | awk '
            $2 == "=>" && $3 == "not" && $4 == "found" {print $1}
            /Error loading shared library / {sub(/^.*Error loading shared library /, ""); sub(/:.*/, ""); print}
        ')
        if command -v apk >/dev/null 2>&1 && [ ! -e "$loader" ]; then
            missing="$missing libc.so.6"
        fi
        if [ -z "$missing" ]; then
            # A version mismatch can be reported even when ldd exits successfully.
            case "$linked" in
                *"not found"*|*"Error relocating"*) fail "cannot load $asset: $linked" ;;
            esac
            [ "$status" -eq 0 ] && [ -n "$linked" ] || fail "cannot load $asset: $linked"
            return
        fi
        [ "$pass" = first ] || fail "still missing after package installation: $missing"
        set -f
        install_missing $missing
        set +f
    done
}

# ldd may execute code. Never invoke it on an unverified download.
if [ "$operating_system" = Linux ] && [ "$verification_status" -eq 0 ]; then
    check_linux_runtime
fi

if [ "$uid" -eq 0 ]; then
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

    write_service > "$downloads/$SERVICE" || fail "could not write $SERVICE"
    install -m 0644 "$downloads/$SERVICE" "/etc/systemd/system/$SERVICE" \
        || fail "could not install $SERVICE"
    systemctl daemon-reload || fail "systemctl daemon-reload failed"
    systemctl enable "$SERVICE" || fail "could not enable $SERVICE"
    printf 'Enabled %s. Create the account, then start it:
  sudo -u yappers env YAPPERS_SERVER_CONFIG_DIR=/var/lib/yappers-server/config YAPPERS_SERVER_DATA_DIR=/var/lib/yappers-server/data %s init
  sudo systemctl start %s
' "$SERVICE" "$BINARY" "$SERVICE"

    if [ "$with_timer" -eq 1 ]; then
        write_update_service > "$downloads/$UPDATE_SERVICE" || fail "could not write $UPDATE_SERVICE"
        write_update_timer > "$downloads/$UPDATE_TIMER" || fail "could not write $UPDATE_TIMER"
        install -m 0644 "$downloads/$UPDATE_SERVICE" "/etc/systemd/system/$UPDATE_SERVICE" \
            || fail "could not install $UPDATE_SERVICE"
        install -m 0644 "$downloads/$UPDATE_TIMER" "/etc/systemd/system/$UPDATE_TIMER" \
            || fail "could not install $UPDATE_TIMER"
        systemctl daemon-reload || fail "systemctl daemon-reload failed"
        systemctl enable --now "$UPDATE_TIMER" || fail "could not enable $UPDATE_TIMER"
        printf 'Enabled %s (weekly update check).\n' "$UPDATE_TIMER"
    fi
fi
