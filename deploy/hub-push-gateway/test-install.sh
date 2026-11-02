#!/usr/bin/env bash
# Pure installer checks: no credentials, root privileges or service calls.
set -Eeuo pipefail
HERE=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
source "$HERE/install.sh"

realpath() { printf '%s\n' "$3"; }
stat() { printf '%s\n' "$MODE"; }
MODE=0:600
[[ $(credential_line hpke.key /root/yappers-push/hpke.key) == 'LoadCredential=hpke.key:/root/yappers-push/hpke.key' ]]
MODE=0:400
[[ $(credential_line apns.p8 /root/yappers-push/apns.p8) == 'LoadCredential=apns.p8:/root/yappers-push/apns.p8' ]]
for MODE in 1000:600 0:644 0:660 0:700; do
    if credential_line fcm.json /root/key >/dev/null 2>&1; then exit 1; fi
done
MODE=0:600
for path in $'/root/bad\npath' '/root/provider key' '/root/key%one' '/root/"key"'; do
    if credential_line hpke.key "$path" >/dev/null 2>&1; then exit 1; fi
done
if main --unknown >/dev/null 2>&1; then exit 1; fi
printf 'Gateway installer checks passed (11 cases).\n'
