#!/usr/bin/env bash
# No root, network or services needed: bash deploy/selfhost/test-helpers.sh
set -Eeuo pipefail
HERE=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
YAPPERS_SELFHOST_LIBRARY=1 source "$HERE/install.sh"
YAPPERS_SERVER_LIBRARY=1 source "$HERE/yappers-server"
TEST_DIR=$(mktemp -d)
trap 'rm -rf -- "$TEST_DIR"' EXIT

assert_eq() {
    [[ $1 == "$2" ]] || { printf 'Expected <%s>, got <%s>\n' "$2" "$1" >&2; exit 1; }
}
contains() { grep -qF -- "$2" <<<"$1"; }

# Installer pure helpers remain usable without executing main.
assert_eq "$(parse_size 40G)" 42949672960
assert_eq "$(parse_size 512MiB)" 536870912
assert_eq "$(parse_size 65G)" "$((MAX_MAILBOX_BUDGET + 1))"
if parse_size invalid >/dev/null; then exit 1; fi
assert_eq "$(mailbox_budgets 4000000)" '4000000 1000000 1000000'
assert_eq "$(mailbox_budgets 4)" '4 196608 200000'
assert_eq "$(mailbox_disk 4000000)" 12000000
valid_tag v1.2.3-rc.1
if valid_tag '../v1.2.3'; then exit 1; fi
valid_domain relay.example.org
if valid_domain 'bad/name'; then exit 1; fi
contains "$(firewall_rules 1)" '80, 443, 8443'

CONF_DIR="$TEST_DIR/etc"
MAILBOX_DATA="$TEST_DIR/mailbox"
STATE_FILE="$CONF_DIR/selfhost.conf"
SERVER_LINK_FILE="$CONF_DIR/server-link.txt"
mkdir -p "$CONF_DIR" "$MAILBOX_DATA"
endpoint=$(printf '%064d' 1)
cat >"$MAILBOX_DATA/mailbox-client.json" <<EOF
{
  "endpoint_id": "$endpoint",
  "direct_addresses": ["192.0.2.1:7843"],
  "relay_urls": ["https://relay.example.org/"]
}
EOF

# Exercise actual argument dispatch and live state reads, bypassing only host setup/root.
server_require_root() { :; }
server_load() { load_state; }
for pkarr in 0 1; do
    printf 'DOMAIN=relay.example.org\nWITH_PKARR=%s\n' "$pkarr" >"$STATE_FILE"
    load_state
    expected=$(server_link "$DOMAIN" "$MAILBOX_DATA/mailbox-client.json" "$WITH_PKARR")
    (
        write_file() { cat >"$1"; }
        output=$(print_result)
        contains "$output" "$expected"
        contains "$output" 'sudo yappers-server link'
        assert_eq "$(cat "$SERVER_LINK_FILE")" "$expected"
    )
    # Force text fallback even on hosts with qrencode installed.
    (
        command() {
            if [[ ${1:-} == -v && ${2:-} == qrencode ]]; then return 1; fi
            builtin command "$@"
        }
        assert_eq "$(server_main link)" "$expected"
    )
    assert_eq "$(cat "$SERVER_LINK_FILE")" "$expected"
    json="{\"v\":1,\"relays\":[\"https://relay.example.org\"],\"mailbox\":{\"endpoint_id\":\"$endpoint\",\"direct_addresses\":[\"192.0.2.1:7843\"],\"relay_urls\":[\"https://relay.example.org/\"]}"
    [[ $pkarr == 0 ]] || json+=',"pkarr":"https://relay.example.org:8443/pkarr"'
    json+='}'
    assert_eq "$expected" "yappers-server:$(printf '%s' "$json" | base64url)"
done

# A route/name/pkarr change must replace the old cached link and reach the QR encoder.
printf 'DOMAIN=new.example.org\nWITH_PKARR=0\n' >"$STATE_FILE"
sed -i 's/192.0.2.1/192.0.2.2/' "$MAILBOX_DATA/mailbox-client.json"
qrencode() { printf '%s\n' "$*" >"$TEST_DIR/qr-args"; printf 'ANSI QR\n'; }
output=$(server_main link)
load_state
expected=$(server_link "$DOMAIN" "$MAILBOX_DATA/mailbox-client.json" "$WITH_PKARR")
assert_eq "$(cat "$SERVER_LINK_FILE")" "$expected"
assert_eq "$(cat "$TEST_DIR/qr-args")" "-t ANSIUTF8 $expected"
contains "$output" 'ANSI QR'
(
    qrencode() { return 1; }
    output=$(server_main link 2>&1)
    contains "$output" "$expected"
    contains "$output" 'QR code unavailable; use the link above'
)
printf 'invalid route\n' >"$MAILBOX_DATA/mailbox-client.json"
if (server_main link) >/dev/null 2>&1; then exit 1; fi
assert_eq "$(cat "$SERVER_LINK_FILE")" "$expected"

# Menu dispatch, invalid choice, EOF and continuation after a failed command.
(
    server_main() { printf '%s\n' "$*" >>"$TEST_DIR/menu-calls"; [[ $1 != status ]]; }
    output=$(server_menu <<<'invalid
1
2
3
4
5
6
7' 2>&1)
    assert_eq "$(cat "$TEST_DIR/menu-calls")" $'link\nstatus\nupgrade\nreinstall\nlogs\nuninstall'
    contains "$output" 'Choose a number from 1 to 7.'
    contains "$output" 'Command failed.'
    server_menu </dev/null >/dev/null
)
assert_eq "$(bash "$HERE/yappers-server" </dev/null)" "$(server_help)"
assert_eq "$(bash "$HERE/yappers-server" help)" "$(server_help)"
if ((EUID != 0)); then
    if output=$(bash "$HERE/yappers-server" link 2>&1); then exit 1; fi
    contains "$output" 'run with sudo'
fi
if server_main logs invalid >/dev/null 2>&1; then exit 1; fi
if server_main status extra >/dev/null 2>&1; then exit 1; fi
if server_main uninstall --invalid >/dev/null 2>&1; then exit 1; fi

# Health failures still report all remaining diagnostics, using real metric names.
(
    relay_healthy() { return 1; }
    mailbox_ready() { :; }
    pkarr_healthy() { printf 'pkarr checked\n' >>"$TEST_DIR/health-calls"; }
    systemctl() { [[ $1 == is-active ]] && printf 'active\n' || printf 'enabled\n'; }
    timeout() { shift; "$@"; }
    openssl() {
        if [[ $1 == s_client ]]; then cat >/dev/null; else printf 'notAfter=Jan 1 00:00:00 2027 GMT\n'; fi
    }
    df() { printf 'Mounted on Avail Use%%\n/var/lib 20G 50%%\n'; }
    curl() { printf 'hub_mailbox_store_bytes 256\nhub_mailbox_store_budget_bytes 1024\n'; }
    WITH_PKARR=1
    if server_status >"$TEST_DIR/status"; then exit 1; fi
    output=$(cat "$TEST_DIR/status")
    contains "$output" 'relay health: FAILED'
    contains "$output" 'mailbox health: ready'
    contains "$output" 'pkarr health: ready'
    contains "$output" 'yappers-firewall.service: active (enabled)'
    contains "$output" 'Certificate expiry: Jan 1 00:00:00 2027 GMT'
    contains "$output" '/var/lib 20G 50%'
    contains "$output" 'Mailbox queue budget: 256 / 1024 bytes (25.0%)'
    relay_healthy() { :; }
    WITH_PKARR=0
    output=$(server_status)
    contains "$output" 'pkarr health: disabled'
    assert_eq "$(cat "$TEST_DIR/health-calls")" 'pkarr checked'
    curl() { printf '# no budget metrics\n'; }
    if server_status >"$TEST_DIR/status"; then exit 1; fi
    contains "$(cat "$TEST_DIR/status")" 'Mailbox queue budget: unavailable (missing metrics)'
)

# Logs select only known units and keep bounded, non-paging output.
(
    journalctl() { printf '%s\n' "$*"; }
    WITH_PKARR=1
    assert_eq "$(server_logs relay)" '-u yappers-relay.service -n 200 --no-pager'
    assert_eq "$(server_logs mailbox)" '-u yappers-mailbox.service -n 200 --no-pager'
    assert_eq "$(server_logs pkarr)" '-u yappers-pkarr.service -n 200 --no-pager'
    assert_eq "$(server_logs)" '-u yappers-relay.service -u yappers-mailbox.service -u yappers-pkarr.service -n 200 --no-pager'
)

# Reinstall pins current, upgrade does not pin; both execute complete local scripts.
(
    LIB_DIR="$TEST_DIR/lib"
    OPT_DIR="$TEST_DIR/opt"
    mkdir -p "$LIB_DIR" "$OPT_DIR"
    readlink() { assert_eq "$1" "$OPT_DIR/current"; printf 'releases/v1.2.3\n'; }
    cat >"$LIB_DIR/install.sh" <<EOF
#!/usr/bin/env bash
printf '%s|%s\n' "\$YAPPERS_RELEASES_REPO" "\$*" >"$TEST_DIR/install-call"
EOF
    RELEASES_REPO=example/yappers
    server_install reinstall
    assert_eq "$(cat "$TEST_DIR/install-call")" 'example/yappers|--version v1.2.3'
    fetch() {
        assert_eq "$1" 'https://raw.githubusercontent.com/example/yappers/main/deploy/selfhost/install.sh'
        cp "$LIB_DIR/install.sh" "$2"
        printf '%s\n' "$2" >"$TEST_DIR/download-path"
    }
    server_install upgrade
    assert_eq "$(cat "$TEST_DIR/install-call")" 'example/yappers|'
    [[ ! -e $(cat "$TEST_DIR/download-path") ]]
    printf 'printf "%%s\\n" "$*" >"%s/uninstall-call"\nexit 23\n' "$TEST_DIR" >"$LIB_DIR/uninstall.sh"
    if server_main uninstall --purge --yes; then exit 1; else assert_eq "$?" 23; fi
    assert_eq "$(cat "$TEST_DIR/uninstall-call")" '--purge --yes'
    fetch() { printf 'partial download\n' >"$2"; return 1; }
    if server_install upgrade; then exit 1; fi
    assert_eq "$(cat "$TEST_DIR/install-call")" 'example/yappers|'
)

# The installer stages and validates all helpers before writing them, with executable modes.
(
    WORK_DIR="$TEST_DIR/staging"
    LIB_DIR="$TEST_DIR/helpers"
    SERVER_CLI="$TEST_DIR/bin/yappers-server"
    mkdir -p "$WORK_DIR" "$LIB_DIR" "$(dirname "$SERVER_CLI")"
    RELEASES_REPO=example/yappers
    fetch() {
        contains "$1" 'https://raw.githubusercontent.com/example/yappers/main/deploy/selfhost/'
        cp "$HERE/${1##*/}" "$2"
    }
    write_file() {
        assert_eq "$2 $3 $4" '0755 root root'
        cat >"$1"
        printf '%s\n' "$1" >>"$TEST_DIR/helper-writes"
    }
    install_cli
    cmp "$HERE/install.sh" "$LIB_DIR/install.sh"
    cmp "$HERE/uninstall.sh" "$LIB_DIR/uninstall.sh"
    cmp "$HERE/time-sync.sh" "$LIB_DIR/time-sync.sh"
    cmp "$HERE/yappers-server" "$SERVER_CLI"
    assert_eq "$(wc -l <"$TEST_DIR/helper-writes" | tr -d ' ')" 4
    rm "$TEST_DIR/helper-writes"
    fetch() { printf 'if then\n' >"$2"; }
    if install_cli 2>/dev/null; then exit 1; fi
    [[ ! -e $TEST_DIR/helper-writes ]]
)




# Pure configuration helpers: source guard executes no clock/service/network command.
YAPPERS_TIME_LIBRARY=1 source "$HERE/time-sync.sh"
contains "$(time_timesyncd_config)" 'NTP=time.cloudflare.com time.google.com time.windows.com pool.ntp.org'
contains "$(time_chrony_config)" 'server time.cloudflare.com iburst'
contains "$(time_chrony_config)" 'server time.google.com iburst'
contains "$(time_chrony_config)" 'server time.windows.com iburst'
contains "$(time_chrony_config)" 'server pool.ntp.org iburst'
contains "$(time_timer_unit)" 'OnUnitActiveSec=10min'
contains "$(time_service_unit)" 'TimeoutStartSec=90'
contains "$(time_service_unit)" 'StandardError=journal'

(
    # A previously synchronized chrony result alone is not proof that this resync got a reply.
    TIME_BACKEND_FILE="$TEST_DIR/mock-time-backend"
    printf 'chrony chrony.service\n' >"$TIME_BACKEND_FILE"
    chronyc() {
        if [[ $* == '-n tracking' ]]; then printf 'Ref time (UTC)  : old unchanged response\n'; fi
        return 0
    }
    sleep() { :; }
    if result=$(time_resync 2>&1); then printf 'Stale NTP status was wrongly called fresh\n' >&2; exit 1; fi
    contains "$result" 'WARNING: no NTP source answered'
)

# Pure managed-unit command-order test, including an already active chrony service.
(
    calls="$TEST_DIR/time-active-chrony-order"
    systemctl() {
        printf 'systemctl %s\n' "$*" >>"$calls"
        # enable --now on an active unit deliberately performs no reload in this mock.
    }
    time_resync() { printf 'resync\n' >>"$calls"; }
    time_activate_and_resync chrony chrony.service
    assert_eq "$(cat "$calls")" $'systemctl enable --now chrony.service\nsystemctl restart chrony.service\nsystemctl enable --now yappers-time-sync.timer\nresync'
    : >"$calls"
    systemctl() {
        printf 'systemctl %s\n' "$*" >>"$calls"
        [[ $1 != restart ]]
    }
    if time_activate_and_resync chrony chrony.service; then exit 1; fi
    if grep -qx 'resync' "$calls"; then printf 'Resync ran after config activation failure\n' >&2; exit 1; fi
)

printf 'Self-host helper tests passed.\n'
