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
# Give the installer only the selected test manager, even on a machine with apt.
for tool in bash sh cp mktemp tr fold cat awk mkdir chmod mv rm; do
    printf '#!/bin/sh\nexec "%s" "$@"\n' "$(type -P "$tool")" > "$WORK/bin/$tool"
    chmod +x "$WORK/bin/$tool"
done
stub ldd 'echo checked >> "$WORK/ldd.log"
if [ -f "$WORK/missing" ] && { [ ! -e "$WORK/packages" ] || [ -e "$WORK/unresolved" ]; }; then
    cat "$WORK/missing"
else
    echo "libc.so.6 => /lib/libc.so.6"
fi'
stub sudo 'echo "sudo $*" >> "$WORK/packages"'
# Keep the piped install test away from the developer's actual terminal and loader.
sed -e 's|/dev/tty|"$WORK/tty"|g' -e 's|loader=/lib64/ld-linux-x86-64.so.2|loader="$WORK/loader"|' \
    "$HERE/install.sh" > "$WORK/install.sh"
: > "$WORK/loader"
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
    rm -f "$WORK/id.seen" "$WORK/curl.log" "$WORK/ldd.log" "$WORK/packages"
    rm -rf "$WORK/home"
    mkdir -p "$WORK/home"
    env PATH="$WORK/bin" HOME="$WORK/home" WORK="$WORK" sh "$WORK/install.sh" "$@"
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
[[ ! -e "$WORK/ldd.log" ]]

# 3. A bad signature installs nothing.
if OPENSSL_VERSION='OpenSSL 3.0.13' VERIFY_STATUS=1 run >/dev/null 2>&1; then
    echo 'installed a binary whose signature failed' >&2; exit 1
fi
if installed; then echo 'left a binary behind after a bad signature' >&2; exit 1; fi
[[ ! -e "$WORK/ldd.log" ]]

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

[[ $(wc -l < "$WORK/ldd.log") -eq 1 && ! -e "$WORK/packages" ]]

# A piped yes is never consent. Refusal prints exactly what the installer would run.
export OPENSSL_VERSION='OpenSSL 3.0.13'
stub apt-get 'exit 99'
printf 'libgcc_s.so.1 => not found\nlibgcc_s.so.1 => not found\n' > "$WORK/missing"
printf 'n\n' > "$WORK/tty"
if run <<<y >"$WORK/out" 2>&1; then exit 1; fi
grep -Fq 'Install the missing packages? [y/N]' "$WORK/out"
grep -Fq 'Run: sudo apt-get install -y libgcc-s1' "$WORK/out"
[[ ! -e "$WORK/packages" && ! -f "$WORK/home/.local/bin/yappers-server" ]]
printf 'y\n' > "$WORK/tty"
run </dev/null >"$WORK/out" 2>&1
installed
grep -Fxq 'sudo apt-get install -y libgcc-s1' "$WORK/packages"
[[ $(wc -l < "$WORK/ldd.log") -eq 2 ]]
rm "$WORK/tty" "$WORK/bin/apt-get"

# Without a terminal, require explicit consent and recheck before replacing the binary.
for command in 'apt-get install -y libgcc-s1' 'dnf install -y libgcc' \
    'pacman -S --needed --noconfirm libgcc' 'zypper --non-interactive install libgcc_s1' 'apk add libgcc'; do
    manager=${command%% *}
    stub "$manager" 'exit 99'
    if run <<<yes >"$WORK/out" 2>&1; then exit 1; fi
    grep -Fq 'Use --install-deps' "$WORK/out"
    grep -Fq "Run: sudo $command" "$WORK/out"
    [[ ! -e "$WORK/packages" ]]
    run --install-deps </dev/null >"$WORK/out" 2>&1
    installed
    grep -Fxq "sudo -n $command" "$WORK/packages"
    [[ $(wc -l < "$WORK/ldd.log") -eq 2 ]]
    rm "$WORK/bin/$manager"
done
stub apk 'exit 99'
printf 'Error loading shared library libgcc_s.so.1: No such file or directory\n' > "$WORK/missing"
: > "$WORK/unresolved"
if run --install-deps </dev/null >"$WORK/out" 2>&1; then exit 1; fi
grep -Fq 'still missing' "$WORK/out"
[[ ! -f "$WORK/home/.local/bin/yappers-server" ]]
printf 'libunknown.so => not found\n' > "$WORK/missing"
if run --install-deps </dev/null >"$WORK/out" 2>&1; then exit 1; fi
grep -Fq 'missing libunknown.so' "$WORK/out"
[[ ! -e "$WORK/packages" ]]
printf 'libc.so.6: version GLIBC_2.35 not found\n' > "$WORK/missing"
if run --install-deps </dev/null >"$WORK/out" 2>&1; then exit 1; fi
grep -Fq 'cannot load' "$WORK/out"
[[ ! -e "$WORK/packages" && ! -f "$WORK/home/.local/bin/yappers-server" ]]
printf 'Server installer checks passed.\n'
