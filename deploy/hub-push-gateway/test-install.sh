#!/usr/bin/env bash
# Pure installer checks: no credentials, root privileges or service calls.
set -Eeuo pipefail
HERE=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
source "$HERE/install.sh"

realpath() { printf '%s\n' "$3"; }
stat() { printf '%s\n' "$MODE"; }
MODE=0:600
[[ $(credential_line hpke.key '/root/provider key') == 'LoadCredential="hpke.key:/root/provider key"' ]]
MODE=0:400
[[ $(credential_line apns.p8 '/root/key%one') == 'LoadCredential="apns.p8:/root/key%%one"' ]]
for MODE in 1000:600 0:644 0:660 0:700; do
    if credential_line fcm.json /root/key >/dev/null 2>&1; then exit 1; fi
done
MODE=0:600
if credential_line hpke.key $'/root/bad\npath' >/dev/null 2>&1; then exit 1; fi
if main --unknown >/dev/null 2>&1; then exit 1; fi
printf 'Gateway installer checks passed (8 cases).\n'
