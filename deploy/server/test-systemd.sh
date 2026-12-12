#!/usr/bin/env bash
# Run as root on a fresh disposable systemd VM with Python 3.
# bash deploy/server/test-systemd.sh /absolute/path/to/yappers-server
# Leaves the installation in place for inspection. Never use a production host.
set -Eeuo pipefail
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
unit=yappers-server.service
base=/var/lib/yappers-server
binary=/usr/local/bin/yappers-server
export TEST_BINARY=${1:?pass the trusted local build of yappers-server}
[[ $EUID == 0 && -d /run/systemd/system && -x $TEST_BINARY ]]
command -v runuser python3 >/dev/null
if [[ -e $base || -e $binary ]] || id yappers &>/dev/null || systemctl cat "$unit" &>/dev/null; then
    echo 'Use a fresh disposable VM without a Yappers installation.' >&2
    exit 1
fi
for n in {1..32}; do
    if id "yappers-bot-$n" &>/dev/null; then echo 'Bot user already exists.' >&2; exit 1; fi
done

# Substitute only local artifact acquisition. test-install.sh covers release
# verification. Exercise the real dependency check, accounts, paths and unit.
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
sed '/^printf .*Reading release version/,/^uid=$(id -u)/c\
cp "$TEST_BINARY" "$downloads/$asset" || exit 1\
verification_status=0\
uid=$(id -u)' "$here/install.sh" > "$work/install.sh"
grep -q '^cp "\$TEST_BINARY"' "$work/install.sh"
sh "$work/install.sh" --systemd
cmp "$TEST_BINARY" "$binary"
cli() {
    runuser -u yappers -- "$binary" --config-dir "$base/config" --data-dir "$base/data" "$@"
}
cli init
systemctl start "$unit"
pid=$(systemctl show -p MainPID --value "$unit")
[[ $pid -gt 1 ]]
ready() {
    for i in {1..60}; do
        systemctl is-active --quiet "$unit" || return 1
        if [[ -S $base/config/control.sock ]] && cli status >/dev/null; then return 0; fi
        sleep 1
    done
    return 1
}
ready
cli bot create smoke
# PrivateTmp and ProtectHome hide common CLI source locations.
install -d -m 0755 "$base/smoke"
cat > "$base/smoke/check.py" <<'PY'
import json, os, pwd, sys
for line in sys.stdin:
    msg = json.loads(line)
    if msg["type"] == "hello":
        user = pwd.getpwuid(os.getuid()).pw_name
        assert user.startswith("yappers-bot-"), user
        with open("/proc/self/status") as status:
            for field in status:
                if field.startswith(("CapEff:", "CapPrm:", "CapAmb:")):
                    assert int(field.split()[1], 16) == 0
        print("smoke ready", user, os.getpid(), file=sys.stderr, flush=True)
    elif msg["type"] == "ping":
        print(json.dumps({"v": 1, "type": "pong", "t": msg["t"]}), flush=True)
    elif msg.get("event") == "stop":
        break
PY
chmod 0644 "$base/smoke/check.py"
check_run() {
    for i in {1..60}; do
        [[ $(systemctl show -p MainPID --value "$unit") == "$pid" ]] || return 1
        if cli bot logs smoke | grep -E 'smoke ready yappers-bot-[0-9]+ ' | awk -v want="$1" 'END {exit NR < want}'; then
            cli bot status smoke | python3 -c 'import json,sys
s=json.load(sys.stdin)
assert s["shouldRun"] and s["host"]["running"] and s["host"]["starts"] == 1'
            return
        fi
        sleep 1
    done
    cli bot logs smoke >&2
    return 1
}
cli bot script set smoke "$base/smoke/check.py" --yes
check_run 1
cli bot restart smoke
check_run 2
if [[ -n ${TEST_SPACE_INVITE:-} ]]; then
    cli bot join smoke "$TEST_SPACE_INVITE" --standard
fi
echo 'Systemd installation and live bot checks passed.'
