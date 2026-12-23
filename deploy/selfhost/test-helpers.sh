#!/usr/bin/env bash
# No root, network or services needed: bash deploy/selfhost/test-helpers.sh
set -Eeuo pipefail
HERE=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
YAPPERS_SELFHOST_LIBRARY=1 source "$HERE/install.sh"
YAPPERS_RELAY_LIBRARY=1 source "$HERE/yappers-relay"
TEST_DIR=$(mktemp -d)
trap 'rm -rf -- "$TEST_DIR"' EXIT

assert_eq() {
    [[ $1 == "$2" ]] || { printf 'Expected <%s>, got <%s>\n' "$2" "$1" >&2; exit 1; }
}
contains() { grep -qF -- "$2" <<<"$1"; }

# SRV-01: generated config contains only upstream-enforced relay limits.
assert_relay_limits() {
    local config=$1 rate=$2 burst=$3
    if contains "$config" 'accept_conn_limit' || contains "$config" 'accept_conn_burst'; then
        printf 'Unimplemented relay connection limits returned\n' >&2; exit 1
    fi
    contains "$config" '[limits.client.rx]'
    contains "$config" "bytes_per_second = $rate"
    contains "$config" "max_burst_bytes = $burst"
    contains "$config" 'per client connection'
}
assert_relay_limits "$(relay_config relay.example.org acme owner@example.org)" 2097152 8388608
assert_relay_limits "$(relay_config relay.example.org certbot owner@example.org)" 2097152 8388608

# Installer pure helpers remain usable without executing main.
assert_eq "$(hex_bytes 0001ff)" '[0,1,255]'
if hex_bytes 0 >/dev/null; then exit 1; fi
if hex_bytes zz >/dev/null; then exit 1; fi
if (parse_args --mailbox-budget 40G) >/dev/null 2>&1; then exit 1; fi
if (parse_args --with-push) >/dev/null 2>&1; then exit 1; fi
valid_tag v1.2.3-rc.1
if valid_tag '../v1.2.3'; then exit 1; fi
valid_domain relay.example.org
account_one=$(printf 'a%.0s' {1..64})
account_two=$(printf 'b%.0s' {1..64})
valid_account "$account_one"
if valid_account ''; then exit 1; fi
if valid_account "$(printf '0%.0s' {1..64})"; then exit 1; fi
if valid_account "$account_one --no-push"; then exit 1; fi
(
    parse_args --allow-account "$account_one" --allow-account="$account_two"
    assert_eq "${OPT_ALLOW_ACCOUNTS[*]}" "$account_one $account_two"
    ALLOW_ACCOUNTS=("${OPT_ALLOW_ACCOUNTS[@]}")
    # MB-4: the mailbox refuses a list without --mode private, so the flags always carry the mode.
    MAILBOX_MODE=private
    assert_eq "$(mailbox_account_flags)" " --mode private --allow-account $account_one --allow-account $account_two"
    # MB-8: a private mailbox without its list is refused, never started public.
    ALLOW_ACCOUNTS=()
    output=$( (mailbox_account_flags) 2>&1) && exit 1
    contains "$output" 'refusing to start it public'
    MAILBOX_MODE=public
    assert_eq "$(mailbox_account_flags)" " --mode public"
    ALLOW_ACCOUNTS=("$account_one")
    if (mailbox_account_flags) >/dev/null 2>&1; then exit 1; fi
    MAILBOX_MODE=""
    if (mailbox_account_flags) >/dev/null 2>&1; then exit 1; fi
)
# MB-4/MB-8 through merge_options: the saved mode decides, and a lost list is an error.
(
    STATE_FILE="$TEST_DIR/mode-state"
    OPT_ALLOW_ACCOUNTS=()
    OPT_DOMAIN=x.example.org
    printf 'MAILBOX_MODE=private\nALLOW_ACCOUNT=%s\n' "$account_one" >"$STATE_FILE"
    (merge_options; assert_eq "$MAILBOX_MODE ${#ALLOW_ACCOUNTS[@]}" 'private 1')
    printf 'MAILBOX_MODE=private\n' >"$STATE_FILE"
    output=$( (merge_options) 2>&1) && exit 1
    contains "$output" 'the mailbox is private but no account is allowed'
    (OPT_MODE=public; merge_options; assert_eq "$MAILBOX_MODE ${#ALLOW_ACCOUNTS[@]}" 'public 0')
    printf 'ALLOW_ACCOUNT=%s\n' "$account_one" >"$STATE_FILE"
    (merge_options; assert_eq "$MAILBOX_MODE" private)
    : >"$STATE_FILE"
    (merge_options; assert_eq "$MAILBOX_MODE" public)
    (OPT_ALLOW_ACCOUNTS=("$account_one"); merge_options; assert_eq "$MAILBOX_MODE" private)
    output=$( (OPT_MODE=public; OPT_ALLOW_ACCOUNTS=("$account_one"); merge_options) 2>&1) && exit 1
    contains "$output" '--mode public takes no --allow-account'
    # MB-10: the relay lists endpoints by default and is open only with --public-relay.
    id1=$(printf 'c%.0s' {1..64})
    RELAY_PUBLIC=0
    RELAY_ENDPOINTS=("$id1")
    MAILBOX_ENDPOINT=""
    contains "$(relay_config relay.example.org acme owner@example.org)" "access.allowlist = [\"$id1\"]"
    RELAY_ENDPOINTS=()
    contains "$(relay_config relay.example.org acme owner@example.org)" 'access.allowlist = []'
    if contains "$(relay_config relay.example.org acme owner@example.org)" 'access = "everyone"'; then exit 1; fi
    RELAY_PUBLIC=1
    contains "$(relay_config relay.example.org acme owner@example.org)" 'access = "everyone"'
    # MB-9: no name made from the IP address unless --dns-suffix says so.
    PUBLIC_IP=203.0.113.7
    DOMAIN=""
    DNS_SUFFIX=""
    PREVIOUS_DOMAIN=""
    output=$( (derive_domain) 2>&1) && exit 1
    contains "$output" 'publish that address to every contact'
    DNS_SUFFIX=sslip.io
    output=$( (derive_domain; echo "$DOMAIN") 2>&1)
    contains "$output" '203-0-113-7.sslip.io'
    contains "$output" 'named after its IP address'
)
(
    fw=$(firewall_rules 0)
    contains "$fw" 'update @web_v6 { ip6 saddr & ffff:ffff:ffff:ffff:: limit rate over 30/second'
    contains "$fw" 'update @quic_v6 { ip6 saddr & ffff:ffff:ffff:ffff:: limit rate over 50/second'
    contains "$fw" 'update @mailbox_v6 { ip6 saddr & ffff:ffff:ffff:ffff:: limit rate over 20/second'
    if grep -q 'size 65536' <<<"$fw"; then exit 1; fi
)
if valid_domain 'bad/name'; then exit 1; fi
contains "$(firewall_rules 1)" '80, 443, 8443'

CONF_DIR="$TEST_DIR/etc"
MAILBOX_DATA="$TEST_DIR/mailbox"
STATE_FILE="$CONF_DIR/selfhost.conf"
SERVER_LINK_FILE="$CONF_DIR/server-link.txt"
mkdir -p "$CONF_DIR" "$MAILBOX_DATA"
store_hex=$(printf '%032d' 1)
key_hex=$(printf '%064d' 2)
source_json="{\"storeId\":$(hex_bytes "$store_hex"),\"serviceKey\":$(hex_bytes "$key_hex"),\"catalogEntry\":[1,2]}"
printf '%s\n' "$source_json" >"$MAILBOX_DATA/mailbox-client.json"
assert_eq "$(mailbox_source "$(printf 'mailbox_store_id=%s\nmailbox_service_key=%s\nmailbox_catalog_entry=0102\n' "$store_hex" "$key_hex")")" "$source_json"
if mailbox_source 'mailbox_store_id=bad' >/dev/null; then exit 1; fi

# The actual readiness helper reads only the running unit fixture_invocation's fixture_startup bodies.
(
    ready=1 fixture_invocation=11111111111111111111111111111111
    fixture_startup=$(printf 'mailbox_store_id=%s\nmailbox_service_key=%s\nmailbox_catalog_entry=0102\nmailbox_describe_reply=0102\n' "$store_hex" "$key_hex")
    systemctl() { [[ $1 == is-active ]] && return "$((1 - ready))"; printf '%s\n' "$fixture_invocation"; }
    journalctl() { contains "$*" "_SYSTEMD_INVOCATION_ID=$fixture_invocation"; printf '%s\n' "$fixture_startup"; }
    write_file() { cat >"$1"; }
    mailbox_ready
    assert_eq "$(cat "$MAILBOX_DATA/mailbox-client.json")" "$source_json"
    server_require_root() { :; }
    server_load() { :; }
    assert_eq "$(server_main mailbox-catalog)" "[$source_json]"
    fixture_startup=mailbox_store_id=bad
    if mailbox_ready; then exit 1; fi
    assert_eq "$(cat "$MAILBOX_DATA/mailbox-client.json")" "$source_json"
    fixture_invocation=''
    if mailbox_ready; then exit 1; fi
    ready=0
    if mailbox_ready; then exit 1; fi
)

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
        contains "$output" 'sudo yappers-relay link'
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
    json="{\"v\":1,\"relays\":[\"https://relay.example.org\"],\"mailbox\":$source_json"
    [[ $pkarr == 0 ]] || json+=',"pkarr":"https://relay.example.org:8443/pkarr"'
    json+='}'
    assert_eq "$expected" "yappers-server:$(printf '%s' "$json" | base64url)"
done

# A route/name/pkarr change must replace the old cached link and reach the QR encoder.
printf 'DOMAIN=new.example.org\nWITH_PKARR=0\n' >"$STATE_FILE"
sed -i 's/\[1,2\]/[1,3]/' "$MAILBOX_DATA/mailbox-client.json"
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
assert_eq "$(bash "$HERE/yappers-relay" </dev/null)" "$(server_help)"
assert_eq "$(bash "$HERE/yappers-relay" help)" "$(server_help)"
if ((EUID != 0)); then
    if output=$(bash "$HERE/yappers-relay" link 2>&1); then exit 1; fi
    contains "$output" 'run with sudo'
fi
if server_main logs invalid >/dev/null 2>&1; then exit 1; fi
if server_main status extra >/dev/null 2>&1; then exit 1; fi
if server_main mailbox-catalog extra >/dev/null 2>&1; then exit 1; fi
if server_main uninstall --invalid >/dev/null 2>&1; then exit 1; fi

# Health failures still report all remaining diagnostics without inventing an HTTP mailbox API.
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
    contains "$output" 'Mailbox reserve: 8 GiB (fixed)'
    relay_healthy() { :; }
    WITH_PKARR=0
    output=$(server_status)
    contains "$output" 'pkarr health: disabled'
    assert_eq "$(cat "$TEST_DIR/health-calls")" 'pkarr checked'
    mailbox_ready() { return 1; }
    if server_status >"$TEST_DIR/status"; then exit 1; fi
    contains "$(cat "$TEST_DIR/status")" 'mailbox health: FAILED'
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

# SRV-09: reinstall and upgrade execute only checksum-verified release helpers.
(
    verify_sums_signature() { :; } # the signature has its own test below
    LIB_DIR="$TEST_DIR/lib" OPT_DIR="$TEST_DIR/opt" RELEASES_REPO=example/yappers
    assets="$TEST_DIR/cli-assets"
    mkdir -p "$LIB_DIR" "$OPT_DIR"
    bash "$HERE/package-helpers.sh" "$assets"
    cat >"$assets/selfhost-install.sh" <<EOF
#!/usr/bin/env bash
printf '%s|%s\n' "\$YAPPERS_RELEASES_REPO" "\$*" >"$TEST_DIR/install-call"
EOF
    (cd "$assets"; sha256sum selfhost-* >SHA256SUMS)
    readlink() { assert_eq "$1" "$OPT_DIR/current"; printf 'releases/v1.2.3\n'; }
    expected_tag=v1.2.3
    fetch() {
        [[ $1 == "https://github.com/example/yappers/releases/download/$expected_tag/"* ]]
        cp "$assets/${1##*/}" "$2"
        printf '%s\n' "$2" >"$TEST_DIR/download-path"
    }
    server_install reinstall
    assert_eq "$(cat "$TEST_DIR/install-call")" 'example/yappers|--version v1.2.3'
    release_tag() { printf 'v2.0.0\n'; }
    expected_tag=v2.0.0
    server_install upgrade
    assert_eq "$(cat "$TEST_DIR/install-call")" 'example/yappers|--version v2.0.0'
    [[ ! -e $(cat "$TEST_DIR/download-path") ]]
    # A syntactically valid but tampered root installer must never execute.
    printf '# changed after checksum\n' >>"$assets/selfhost-install.sh"
    if (server_install upgrade) >/dev/null 2>&1; then exit 1; fi
    assert_eq "$(cat "$TEST_DIR/install-call")" 'example/yappers|--version v2.0.0'
    fetch() { printf 'partial download\n' >"$2"; return 1; }
    if server_install upgrade; then exit 1; fi
    assert_eq "$(cat "$TEST_DIR/install-call")" 'example/yappers|--version v2.0.0'
    printf 'printf "%%s\\n" "$*" >"%s/uninstall-call"\nexit 23\n' "$TEST_DIR" >"$LIB_DIR/uninstall.sh"
    if server_main uninstall --purge --yes; then exit 1; else assert_eq "$?" 23; fi
    assert_eq "$(cat "$TEST_DIR/uninstall-call")" '--purge --yes'
)

# Stage all five checksum-bound assets before writing any root helper.
(
    WORK_DIR="$TEST_DIR/staging" LIB_DIR="$TEST_DIR/helpers"
    SERVER_CLI="$TEST_DIR/bin/yappers-relay" RELEASE_TAG=v1.2.3
    assets="$TEST_DIR/helper-assets"
    mkdir -p "$WORK_DIR" "$LIB_DIR" "$(dirname "$SERVER_CLI")" "$assets"
    printf '%064d  hub-mailbox-linux-x86_64\n' 1 >"$assets/SHA256SUMS"
    bash "$HERE/package-helpers.sh" "$assets"
    bash "$HERE/package-helpers.sh" "$assets"
    assert_eq "$(wc -l <"$assets/SHA256SUMS" | tr -d ' ')" 6
    contains "$(cat "$assets/SHA256SUMS")" 'hub-mailbox-linux-x86_64'
    cp "$assets/SHA256SUMS" "$WORK_DIR/SHA256SUMS"
    RELEASES_REPO=example/yappers
    fetch() {
        [[ $1 == https://github.com/example/yappers/releases/download/v1.2.3/selfhost-* ]]
        cp "$assets/${1##*/}" "$2"
    }
    write_file() {
        assert_eq "$2 $3 $4" '0755 root root'
        cat >"$1"
        printf '%s\n' "$1" >>"$TEST_DIR/helper-writes"
    }
    install_cli
    for name in install.sh uninstall.sh time-sync.sh relay-node.sh; do cmp "$HERE/$name" "$LIB_DIR/$name"; done
    cmp "$HERE/yappers-relay" "$SERVER_CLI"
    assert_eq "$(wc -l <"$TEST_DIR/helper-writes" | tr -d ' ')" 5
    rm "$TEST_DIR/helper-writes"
    printf '# tampered last helper\n' >>"$assets/selfhost-yappers-relay"
    if (install_cli) >/dev/null 2>&1; then exit 1; fi
    [[ ! -e $TEST_DIR/helper-writes ]]
    # Missing checksums are a refusal, with no main/legacy fallback.
    : >"$WORK_DIR/SHA256SUMS"
    if (install_cli) >/dev/null 2>&1; then exit 1; fi
    [[ ! -e $TEST_DIR/helper-writes ]]
)

# Reinstall verifies already-executable binaries too (all host operations mocked).
(
    verify_sums_signature() { :; } # the signature has its own test below
    WORK_DIR="$TEST_DIR/binary-stage" OPT_DIR="$TEST_DIR/binary-opt"
    RELEASE_TAG=v1.2.3 ARCH=x86_64 WITH_PKARR=0 RELEASES_REPO=example/yappers
    assets="$TEST_DIR/binary-assets"
    mkdir -p "$WORK_DIR" "$assets" "$OPT_DIR/releases/$RELEASE_TAG"
    for name in hub-mailbox iroh-relay; do
        printf 'correct-%s\n' "$name" >"$assets/$name-linux-$ARCH"
        printf 'tampered\n' >"$OPT_DIR/releases/$RELEASE_TAG/$name"
        chmod +x "$OPT_DIR/releases/$RELEASE_TAG/$name"
    done
    printf 'unit\n' >"$assets/hub-mailbox.service"
    (cd "$assets"; sha256sum hub-* iroh-* >SHA256SUMS)
    fetch() {
        [[ $1 == https://github.com/example/yappers/releases/download/v1.2.3/* ]]
        cp "$assets/${1##*/}" "$2"
    }
    install() {
        local src=${@: -2:1} dst=${@: -1}
        mkdir -p "$(dirname "$dst")"
        cp "$src" "$dst"
        chmod +x "$dst"
    }
    say() { :; }
    install_release
    for name in hub-mailbox iroh-relay; do
        cmp "$assets/$name-linux-$ARCH" "$OPT_DIR/releases/$RELEASE_TAG/$name"
    done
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

# install.sh helpers the relay node shares: the DNS hint, per-port owners, backups.
contains "$(dns_records_to_add n.example.org 192.0.2.7 $'2001:db8::7\n2001:db8::8')" \
    'n.example.org  AAAA  2001:db8::7'
if contains "$(dns_records_to_add n.example.org 192.0.2.7 '')" AAAA; then exit 1; fi
(
    port_owners() { [[ $2 == 8443 || $2 == 80 ]] && printf 'nginx 42\n'; return 0; }
    process_unit() { printf 'nginx.service\n'; }
    check_ports tcp:8443:nginx.service tcp:443
    output=$( (check_ports tcp:80:iroh-relay.service) 2>&1) && exit 1
    contains "$output" '80/tcp: nginx (pid 42, unit nginx.service)'
)
(
    WORK_DIR="$TEST_DIR/backup"
    mkdir -p "$WORK_DIR"
    chown() { :; }
    install() {
        local args=()
        while (($#)); do
            case $1 in -o | -g) shift 2 ;; *) args+=("$1"); shift ;; esac
        done
        command install "${args[@]}"
    }
    BACKUP_STAMP=S1
    printf 'one\n' | write_file "$WORK_DIR/f" 0644 root root
    [[ ! -e $WORK_DIR/f.bak-S1 ]]
    if printf 'one\n' | write_file "$WORK_DIR/f" 0644 root root; then exit 1; fi
    [[ ! -e $WORK_DIR/f.bak-S1 ]]
    printf 'two\n' | write_file "$WORK_DIR/f" 0644 root root
    assert_eq "$(cat "$WORK_DIR/f.bak-S1")" one
    assert_eq "$(cat "$WORK_DIR/f")" two
)

# The relay node (relay-node.sh) as a library: configs, options, binaries, health, CLI.
(
    YAPPERS_NODE_LIBRARY=1 source "$HERE/relay-node.sh"
    WORK_DIR="$TEST_DIR/node"
    mkdir -p "$WORK_DIR"
    # Without root: no owners.
    chown() { :; }
    install() {
        local args=()
        while (($#)); do
            case $1 in -o | -g) shift 2 ;; *) args+=("$1"); shift ;; esac
        done
        command install "${args[@]}"
    }

    valid_node_name us-1.relay.yappers.io
    valid_node_name eu-12.relay.yappers.io
    valid_node_name relay1.yappers.io
    valid_node_name relay.example.org
    for name in us.relay.yappers.io us-0.relay.yappers.io foo.yappers.io us-1.yappers.io 'bad/name'; do
        if valid_node_name "$name"; then printf 'accepted %s\n' "$name" >&2; exit 1; fi
    done
    version_at_least 1.26.0 1.25.1
    version_at_least 1.25.1 1.25.1
    if version_at_least 1.22.1 1.25.1; then exit 1; fi
    valid_binaries release
    valid_binaries dir:/root/yappers-bin
    if valid_binaries build; then exit 1; fi
    if valid_binaries build:abc; then exit 1; fi
    if valid_binaries dir:; then exit 1; fi
    if valid_binaries nightly; then exit 1; fi

    relay=$(node_relay_config us-1.relay.yappers.io)
    assert_relay_limits "$relay" 8388608 16777216
    contains "$relay" 'hostname = "us-1.relay.yappers.io"'
    contains "$relay" 'quic_bind_addr = "[::]:7842"'
    contains "$relay" 'manual_cert_path = "/etc/iroh-relay/certs/default.crt"'
    contains "$relay" 'enable_quic_addr_discovery = true'
    pkarr=$(node_pkarr_config us-1.relay.yappers.io 203.0.113.9)
    contains "$pkarr" 'pkarr_put_rate_limit = "disabled"'
    contains "$pkarr" $'[http]\nport = 8444\nbind_addr = "127.0.0.1"'
    contains "$pkarr" 'rr_a = "203.0.113.9"'
    contains "$pkarr" 'origins = ["us-1.relay.yappers.io.", "."]'
    contains "$pkarr" 'bind_addr = "127.0.0.1:9091"'
    limits=$(node_nginx_limits)
    contains "$limits" 'zone=yappers_pkarr_put:10m rate=1r/s;'
    contains "$limits" 'zone=yappers_pkarr_get:10m rate=50r/s;'
    contains "$limits" 'zone=yappers_pkarr_put_site:10m rate=10r/s;'
    site=$(node_nginx_site us-1.relay.yappers.io 'us-1.relay.yappers.io relay2.yappers.io' 1.26.3)
    contains "$site" '    listen 8443 ssl;'
    contains "$site" '    http2 on;'
    contains "$site" 'server_name us-1.relay.yappers.io relay2.yappers.io;'
    contains "$site" 'ssl_certificate /etc/letsencrypt/live/us-1.relay.yappers.io/fullchain.pem;'
    contains "$site" 'limit_req zone=yappers_pkarr_put burst=60 nodelay;'
    contains "$site" 'limit_req zone=yappers_pkarr_get burst=500 nodelay;'
    contains "$site" 'limit_req zone=yappers_pkarr_put_site burst=300 nodelay;'
    contains "$site" 'proxy_pass http://127.0.0.1:8444;'
    contains "$site" 'proxy_set_header X-Forwarded-For $remote_addr;'
    old=$(node_nginx_site n.example.org n.example.org 1.22.1)
    contains "$old" '    listen [::]:8443 ssl http2;'
    if contains "$old" 'http2 on'; then exit 1; fi
    contains "$(node_hook pre n.example.org)" 'systemctl stop iroh-relay.service || true'
    contains "$(node_hook post n.example.org)" 'systemctl start iroh-relay.service || true'
    contains "$(node_hook deploy-relay n.example.org)" \
        'install -m 640 -o iroh-relay -g iroh-relay /etc/letsencrypt/live/n.example.org/privkey.pem /etc/iroh-relay/certs/default.key'
    contains "$(node_hook deploy-nginx n.example.org)" 'systemctl reload nginx'
    contains "$(node_relay_unit)" 'AmbientCapabilities=CAP_NET_BIND_SERVICE'
    contains "$(node_pkarr_unit)" 'ReadWritePaths=/var/lib/iroh-dns-server'
    contains "$(node_mailbox_dropin n.example.org)" \
        '--bind-port 7843 --relay-url https://n.example.org'
    contains "$(node_mailbox_dropin n.example.org)" 'Environment=RUST_LOG=warn'
    if contains "$(node_mailbox_unit)" '--no-push'; then exit 1; fi

    WITH_MAILBOX=0
    specs=$(node_port_specs)
    contains "$specs" 'tcp:8443:nginx.service'
    contains "$specs" 'tcp:8444:iroh-dns-server.service'
    if contains "$specs" 7843; then exit 1; fi
    WITH_MAILBOX=1
    contains "$(node_port_specs)" 'udp:7843:hub-mailbox.service'

    # Options: the saved state, then this run's options; names checked.
    NODE_STATE="$TEST_DIR/relay-node.conf"
    printf 'DOMAIN=us-1.relay.yappers.io\nWITH_MAILBOX=1\nBINARIES=dir:/root/bin\n' >"$NODE_STATE"
    (
        OPT_ALIASES=" B.example.org a.example.org a.example.org"
        node_merge_options
        assert_eq "$DOMAIN $WITH_MAILBOX $BINARIES $WITH_PKARR" 'us-1.relay.yappers.io 1 dir:/root/bin 1'
        assert_eq "$ALIASES" 'a.example.org b.example.org'
        if (node_parse_args --mailbox-budget 8G) >/dev/null 2>&1; then exit 1; fi
        NODE_STATE="$TEST_DIR/saved.conf"
        node_save_state
        contains "$(cat "$NODE_STATE")" 'ALIASES=a.example.org b.example.org'
        contains "$(cat "$NODE_STATE")" 'BINARIES=dir:/root/bin'
    )
    output=$( (OPT_DOMAIN=us.relay.yappers.io node_merge_options) 2>&1) && exit 1
    contains "$output" "'us.relay.yappers.io' is no node name"
    output=$( (OPT_BINARIES=nightly node_merge_options) 2>&1) && exit 1
    contains "$output" '--binaries takes release'
    output=$( (NODE_STATE="$TEST_DIR/missing.conf" node_merge_options) 2>&1) && exit 1
    contains "$output" '--domain is needed on the first run'

    # Binaries: the replaced one stays as .prev-STAMP; an unchanged one changes nothing.
    (
        STAGE_DIR="$TEST_DIR/stage2" BIN_DIR="$TEST_DIR/bin" STAMP=S2 ARCH=x86_64
        mkdir -p "$STAGE_DIR" "$BIN_DIR"
        note() { :; }
        # Shell stand-ins are no ELF files: the architecture check is tested on its own below.
        elf_arch() { printf 'x86_64\n'; }
        printf '#!/bin/sh\necho v1\n' >"$STAGE_DIR/iroh-relay"
        chmod +x "$STAGE_DIR/iroh-relay"
        CHANGED_UNITS=()
        install_binary iroh-relay iroh-relay.service
        assert_eq "${CHANGED_UNITS[*]}" iroh-relay.service
        [[ ! -e $BIN_DIR/iroh-relay.prev-S2 ]]
        CHANGED_UNITS=()
        install_binary iroh-relay iroh-relay.service
        assert_eq "${#CHANGED_UNITS[@]}" 0
        printf '#!/bin/sh\necho v2\n' >"$STAGE_DIR/iroh-relay"
        install_binary iroh-relay iroh-relay.service
        assert_eq "$("$BIN_DIR/iroh-relay.prev-S2")" v1
        assert_eq "$("$BIN_DIR/iroh-relay")" v2
        printf '#!/bin/sh\nexit 1\n' >"$STAGE_DIR/iroh-relay"
        output=$( (install_binary iroh-relay iroh-relay.service) 2>&1) && exit 1
        contains "$output" 'does not run on this host'
        assert_eq "$("$BIN_DIR/iroh-relay")" v2
    )

    # A stable StoreId and current flags survive a second installation turn.
    (
        MAILBOX_DATA="$TEST_DIR/node-mailbox" UNIT_DIR="$TEST_DIR/units"
        MAILBOX_DROPIN="$UNIT_DIR/hub-mailbox.service.d/policy.conf"
        DOMAIN=us-1.relay.yappers.io CHANGED_UNITS=()
        write_node_mailbox
        identity=$(cat "$MAILBOX_DATA/store.env")
        [[ $identity =~ ^HUB_MAILBOX_STORE_ID=[0-9a-f]{32}$ ]]
        contains "$(cat "$UNIT_DIR/hub-mailbox.service")" "ReadWritePaths=$MAILBOX_DATA"
        contains "$(cat "$MAILBOX_DROPIN")" '--store-id ${HUB_MAILBOX_STORE_ID}'
        contains "$(cat "$MAILBOX_DROPIN")" '--relay-url https://us-1.relay.yappers.io'
        contains "${CHANGED_UNITS[*]}" hub-mailbox.service
        CHANGED_UNITS=()
        write_node_mailbox
        assert_eq "$(cat "$MAILBOX_DATA/store.env")" "$identity"
        assert_eq "${#CHANGED_UNITS[@]}" 0
        printf 'HUB_MAILBOX_STORE_ID=bad\n' >"$MAILBOX_DATA/store.env"
        if (write_node_mailbox) >/dev/null 2>&1; then exit 1; fi
    )

    # The health check names each failure and counts them.
    (
        DOMAIN=us-1.relay.yappers.io WITH_MAILBOX=1
        relay_healthy() { :; }
        relay_captive_portal() { :; }
        port_owners() { printf 'x 1\n'; }
        timedatectl() { printf 'yes\n'; }
        openssl() { :; }
        mailbox_ready() { :; }
        curl() {
            case "$*" in
                *"%{http_code}"*) printf '404' ;;
                *metrics*) printf 'hub_mailbox_store_budget_bytes 1\n' ;;
            esac
        }
        output=$(node_health)
        contains "$output" 'ok    pkarr GET through nginx on 8443 (HTTP 404)'
        contains "$output" 'ok    mailbox current startup and catalog'
        if contains "$output" FAIL; then exit 1; fi
        curl() { case "$*" in *"%{http_code}"*) printf '502' ;; *healthcheck*) return 7 ;; esac; }
        timedatectl() { printf 'no\n'; }
        mailbox_ready() { return 1; }
        status=0
        output=$(node_health) || status=$?
        assert_eq "$status" 4
        contains "$output" 'FAIL  pkarr GET through nginx on 8443 (HTTP 502)'
        contains "$output" 'FAIL  iroh-dns-server on 127.0.0.1:8444'
        contains "$output" 'FAIL  clock NTP-synchronized (timedatectl)'
        contains "$output" 'FAIL  mailbox current startup and catalog'
    )

    # Every VPS: binaries for another CPU are refused by name, before they run.
    elf() { printf '\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x02\x00'"$1"'\x00' >"$2"; }
    elf '\x3e' "$TEST_DIR/x86"
    elf '\xb7' "$TEST_DIR/arm"
    elf '\x28' "$TEST_DIR/arm32"
    printf '#!/bin/sh\n' >"$TEST_DIR/script"
    assert_eq "$(elf_arch "$TEST_DIR/x86")" x86_64
    assert_eq "$(elf_arch "$TEST_DIR/arm")" aarch64
    assert_eq "$(elf_arch "$TEST_DIR/arm32")" machine-40
    assert_eq "$(elf_arch "$TEST_DIR/script")" not-elf
    (
        STAGE_DIR="$TEST_DIR/stage3" BIN_DIR="$TEST_DIR/bin3" ARCH=x86_64
        mkdir -p "$STAGE_DIR" "$BIN_DIR"
        cp "$TEST_DIR/arm" "$STAGE_DIR/iroh-relay"
        output=$( (install_binary iroh-relay iroh-relay.service) 2>&1) && exit 1
        contains "$output" 'iroh-relay is built for aarch64, but this host is x86_64'
        [[ ! -e $BIN_DIR/iroh-relay ]]
    )

    # --harden: key-only SSH only when root has a key, checked by sshd first; a base
    # firewall that drops by default but lets in SSH and the node.
    printf 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIExample owner@laptop\n' >"$TEST_DIR/keys"
    root_has_ssh_key "$TEST_DIR/keys"
    printf '# ssh-ed25519 AAAA commented out\n\n' >"$TEST_DIR/nokeys"
    if root_has_ssh_key "$TEST_DIR/nokeys"; then exit 1; fi
    if root_has_ssh_key "$TEST_DIR/missing-keys"; then exit 1; fi
    contains "$(harden_sshd_config)" 'PasswordAuthentication no'
    contains "$(harden_sshd_config)" 'PermitRootLogin prohibit-password'
    rules=$(base_firewall_rules 2222 1)
    contains "$rules" 'type filter hook input priority filter; policy drop;'
    contains "$rules" 'tcp dport 2222 ct state new update @ssh_v4 { ip saddr limit rate over 30/minute burst 30 packets } drop'
    contains "$rules" 'tcp dport 2222 accept'
    contains "$rules" 'tcp dport { 80, 443, 8443 } accept'
    contains "$rules" 'udp dport { 7842, 7843 } accept'
    contains "$(base_firewall_rules 22 0)" 'udp dport { 7842 } accept'
    (
        SSHD_DROPIN="$TEST_DIR/sshd/10-yappers-harden.conf"
        WORK_DIR="$TEST_DIR/harden"
        mkdir -p "$WORK_DIR"
        root_has_ssh_key() { return 1; }
        output=$(harden_ssh 2>&1)
        contains "$output" 'root has no SSH key'
        [[ ! -e $SSHD_DROPIN ]]
        root_has_ssh_key() { :; }
        sshd() { return 1; }
        output=$( (harden_ssh) 2>&1) && exit 1
        contains "$output" 'sshd refused the key-only settings'
        [[ ! -e $SSHD_DROPIN ]]
        sshd() { :; }
        systemctl() { printf '%s\n' "$*" >>"$TEST_DIR/harden-systemctl"; }
        note() { :; }
        harden_ssh
        contains "$(cat "$SSHD_DROPIN")" 'KbdInteractiveAuthentication no'
        assert_eq "$(cat "$TEST_DIR/harden-systemctl")" 'reload ssh'
    )

    # yappers-relay status on a node: the node's health, its units, no mailbox lines without it.
    (
        NODE=1 WITH_MAILBOX=0 DOMAIN=us-1.relay.yappers.io
        node_health() { printf '  FAIL  relay\n'; return 1; }
        systemctl() { [[ $1 == is-active ]] && printf 'active\n' || printf 'enabled\n'; }
        timeout() { shift; "$@"; }
        openssl() {
            if [[ $1 == s_client ]]; then cat >/dev/null; else printf 'notAfter=Jan 1 00:00:00 2027 GMT\n'; fi
        }
        status=0
        output=$(server_status) || status=$?
        assert_eq "$status" 1
        contains "$output" '  FAIL  relay'
        contains "$output" 'nginx.service: active (enabled)'
        contains "$output" 'iroh-dns-server.service: active (enabled)'
        if contains "$output" 'health: ready'; then exit 1; fi
        if contains "$output" 'Mailbox'; then exit 1; fi
    )

    # yappers-relay on a node: node units, relay-node.sh re-run with options, no uninstall.
    (
        NODE=1 WITH_PKARR=1
        journalctl() { printf '%s\n' "$*"; }
        assert_eq "$(server_logs pkarr)" '-u iroh-dns-server.service -n 200 --no-pager'
        assert_eq "$(server_logs)" \
            '-u iroh-relay.service -u hub-mailbox.service -u iroh-dns-server.service -n 200 --no-pager'
        LIB_DIR="$TEST_DIR/node-lib"
        mkdir -p "$LIB_DIR"
        printf 'printf "%%s\\n" "$*" >"%s/node-call"\n' "$TEST_DIR" >"$LIB_DIR/relay-node.sh"
        server_install upgrade --binaries dir:/root/bin
        assert_eq "$(cat "$TEST_DIR/node-call")" '--binaries dir:/root/bin'
        NODE_STATE_FILE="$NODE_STATE"
        server_require_root() { :; }
        server_load() { NODE=1; }
        server_main upgrade --with-mailbox
        assert_eq "$(cat "$TEST_DIR/node-call")" '--with-mailbox'
        output=$( (server_main uninstall) 2>&1) && exit 1
        contains "$output" 'a relay node is removed by hand'
        NODE_STATE_FILE="$TEST_DIR/none"
        if server_main upgrade --with-mailbox >/dev/null 2>&1; then exit 1; fi
    )
)

# RT-4: SHA256SUMS counts only with a valid SHA256SUMS.sig from the update key.
(
    RELEASES_REPO=example/yappers
    WORK_DIR="$TEST_DIR/sig-work"
    assets="$TEST_DIR/sig-assets"
    mkdir -p "$WORK_DIR" "$assets"
    openssl genpkey -algorithm ed25519 -out "$assets/key.pem" 2>/dev/null
    UPDATE_PUBLIC_KEY=$(openssl pkey -in "$assets/key.pem" -pubout -outform DER | tail -c 32 | openssl base64 -A)
    printf 'abc  hub-mailbox-linux-x86_64
' >"$assets/SHA256SUMS"
    printf '1.2.3
' >"$assets/VERSION"
    sign_sums() {
        openssl dgst -sha256 -binary -out "$assets/digest" "$assets/SHA256SUMS"
        { printf 'yappers-release-sums-v1
1.2.3
'; cat "$assets/digest"; } >"$assets/message"
        openssl pkeyutl -sign -inkey "$assets/key.pem" -rawin -in "$assets/message" -out "$assets/sig.bin"
        openssl base64 -A -in "$assets/sig.bin" >"$assets/SHA256SUMS.sig"
    }
    sign_sums
    fetch() { cp "$assets/${1##*/}" "$2"; }
    cp "$assets/SHA256SUMS" "$WORK_DIR/SHA256SUMS"
    verify_sums_signature v1.2.3
    # A binary and a recomputed checksum file without a fresh signature must fail.
    printf 'def  hub-mailbox-linux-x86_64
' >"$WORK_DIR/SHA256SUMS"
    if (verify_sums_signature v1.2.3) >/dev/null 2>&1; then exit 1; fi
    # No signature at all fails too.
    cp "$assets/SHA256SUMS" "$WORK_DIR/SHA256SUMS"
    rm "$assets/SHA256SUMS.sig"
    if (verify_sums_signature v1.2.3) >/dev/null 2>&1; then exit 1; fi
)

printf 'Self-host helper tests passed.\n'
