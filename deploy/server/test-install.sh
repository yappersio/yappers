#!/usr/bin/env bash
# Installer checks with every outside command stubbed: no network, root or service calls.
# The installer must refuse an unverifiable binary unless told otherwise, and must never fetch
# what it installs as root besides the signed binary.
set -Eeuo pipefail
HERE=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

mkdir -p "$WORK/bin" "$WORK/release" "$WORK/units"
printf '0.0.2\n' > "$WORK/release/VERSION"
printf 'binary' > "$WORK/release/yappers-server-x86_64-unknown-linux-gnu"
printf 'c2ln\n' > "$WORK/release/yappers-server-x86_64-unknown-linux-gnu.sig"

stub() { printf '#!/usr/bin/env bash\n%s\n' "$2" > "$WORK/bin/$1"; chmod +x "$WORK/bin/$1"; }
stub uname '[ "$1" = -s ] && echo Linux || echo x86_64'
# Serves a release file by its name and logs every URL asked for.
stub curl 'out=; url=; while [ $# -gt 0 ]; do case "$1" in -o) out=$2; shift ;; https://*) url=$1 ;; esac; shift; done
printf "%s\n" "$url" >> "$WORK/curl.log"; cp "$WORK/release/${url##*/}" "$out"'
stub openssl 'case "$1" in
  version) echo "$OPENSSL_VERSION" ;;
  pkeyutl) exit "${VERIFY_STATUS:-0}" ;;
  *) while [ $# -gt 0 ]; do [ "$1" = -out ] && : > "$2"; shift; done ;;
esac'
# The first plain `id -u` decides the binary folder (a user one here); every later one is root.
stub id '[ $# -gt 1 ] && exit 0; if [ -e "$WORK/id.seen" ]; then echo 0; else : > "$WORK/id.seen"; echo 1000; fi'
stub getent 'exit 0'
stub groupadd 'exit 0'
stub useradd 'exit 0'
stub systemctl 'printf "%s\n" "$*" >> "$WORK/systemctl.log"'
# Logs what would be installed; a unit file is kept for inspection.
stub install 'last=; for arg; do last=$arg; done; [ "$1" = -m ] && cp "$3" "$WORK/units/${last##*/}"; exit 0'

run() {
    rm -f "$WORK/id.seen" "$WORK/curl.log"
    rm -rf "$WORK/home"
    mkdir -p "$WORK/home"
    env PATH="$WORK/bin:$PATH" HOME="$WORK/home" WORK="$WORK" sh "$HERE/install.sh" "$@"
}
installed() { [ -f "$WORK/home/.local/bin/yappers-server" ]; }

# 1. Without OpenSSL 3 nothing is installed.
if OPENSSL_VERSION='OpenSSL 1.1.1w' run >/dev/null 2>&1; then
    echo 'installed without a verifier' >&2; exit 1
fi
if installed; then echo 'left a binary behind without a verifier' >&2; exit 1; fi

# 2. --no-verify is the explicit way past it.
OPENSSL_VERSION='LibreSSL 3.3.6' run --no-verify >/dev/null 2>&1
installed

# 3. A bad signature installs nothing.
if OPENSSL_VERSION='OpenSSL 3.0.13' VERIFY_STATUS=1 run >/dev/null 2>&1; then
    echo 'installed a binary whose signature failed' >&2; exit 1
fi
if installed; then echo 'left a binary behind after a bad signature' >&2; exit 1; fi

# 4. --systemd --timer fetches only the release files and writes the units from the script.
OPENSSL_VERSION='OpenSSL 3.0.13' run --systemd --timer >/dev/null 2>&1
installed
if grep -Eq '\.(service|timer)$' "$WORK/curl.log"; then
    echo 'a systemd unit was downloaded' >&2; exit 1
fi
grep -q '^ExecStart=/usr/local/bin/yappers-server run$' "$WORK/units/yappers-server.service"
grep -q '^ExecStart=/usr/local/bin/yappers-server update --check$' \
    "$WORK/units/yappers-server-update.service"
grep -q '^OnCalendar=weekly$' "$WORK/units/yappers-server-update.timer"
grep -q 'enable --now yappers-server-update.timer' "$WORK/systemctl.log"

printf 'Server installer checks passed (4 cases).\n'
