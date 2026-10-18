#!/usr/bin/env bash
# Yappers self-host: one relay (iroh-relay), one mailbox (hub-mailbox) and, with --with-pkarr,
# one pkarr server (iroh-dns-server) on one Debian 12/13 or Ubuntu 22.04/24.04 host, x86_64 or
# aarch64, all three from one Yappers release. Re-run it to upgrade: it keeps endpoint.key, the
# stores and the options of the last run. See deploy/selfhost/README.md.
#
#   curl -fsSL https://raw.githubusercontent.com/yappersio/yappers/main/deploy/selfhost/install.sh \
#     | sudo bash -s -- --domain relay.example.org --email you@example.org
#
# Everything runs from main() at the end, so a truncated download runs nothing.

set -Eeuo pipefail
umask 022

# -- Release ----------------------------------------------------------------------------------

# Where the binaries come from: the latest release of this repository, or --version. Each
# release carries hub-mailbox, iroh-relay and iroh-dns-server for Linux x86_64 and aarch64, built
# by its release workflow (which pins the relay's version), and SHA256SUMS over its files.
RELEASES_REPO="${YAPPERS_RELEASES_REPO:-yappersio/yappers}"

# -- Layout -----------------------------------------------------------------------------------

CONF_DIR=/etc/yappers
STATE_FILE="$CONF_DIR/selfhost.conf"
RELAY_CONF="$CONF_DIR/relay.toml"
MAILBOX_POLICY="$CONF_DIR/hub-mailbox.toml"
PKARR_CONF="$CONF_DIR/pkarr.toml"
FIREWALL_RULES="$CONF_DIR/firewall.nft"
SERVER_LINK_FILE="$CONF_DIR/server-link.txt"
OPT_DIR=/opt/yappers
LIB_DIR=/usr/local/lib/yappers-selfhost
SERVER_CLI=/usr/local/bin/yappers-server
CERT_DEPLOY_HOOK="$LIB_DIR/cert-deploy"
UNIT_DIR=/etc/systemd/system
RELAY_DATA=/var/lib/yappers-relay
MAILBOX_DATA=/var/lib/yappers-mailbox
PKARR_DATA=/var/lib/yappers-pkarr
CERTBOT_NAME=yappers-selfhost

RELAY_USER=yappers-relay
MAILBOX_USER=yappers-mailbox
PKARR_USER=yappers-pkarr

RELAY_UNIT=yappers-relay.service
MAILBOX_UNIT=yappers-mailbox.service
PKARR_UNIT=yappers-pkarr.service
FIREWALL_UNIT=yappers-firewall.service

QUIC_PORT=7842
MAILBOX_PORT=7843
PKARR_PORT=8443
RELAY_METRICS=127.0.0.1:9090
MAILBOX_HEALTH=127.0.0.1:9464
PKARR_METRICS=127.0.0.1:9117
PKARR_DNS_PORT=5300

# The mailbox's queue budget may not exceed this (`store_budget_bytes` in hub-mailbox).
MAX_MAILBOX_BUDGET=$((64 * 1024 * 1024 * 1024))
# The least the resolver and recovery budgets may be (hub-mailbox's policy.rs).
MIN_RESOLVER_BUDGET=196608
MIN_RECOVERY_BUDGET=200000
DEFAULT_MAILBOX_BUDGET=$((40 * 1024 * 1024 * 1024))
GIB=$((1024 * 1024 * 1024))

# -- Options ----------------------------------------------------------------------------------

OPT_DOMAIN=""
OPT_IP=""
OPT_DNS_SUFFIX=""
OPT_EMAIL=""
OPT_PKARR=""
OPT_PUSH=""
OPT_BUDGET=""
OPT_VERSION=""
ASSUME_YES=0

# The options of the last run, read from $STATE_FILE.
DOMAIN=""
PREVIOUS_DOMAIN=""
PUBLIC_IP=""
DNS_SUFFIX=""
EMAIL=""
WITH_PKARR=0
# The mailbox wakes phones through the release's default push gateway; 0 turns it off.
WITH_PUSH=1
MAILBOX_BUDGET=""
TLS_MODE=""

ARCH=""
WORK_DIR=""
# The packages this run installed, for an honest word when it stops.
INSTALLED=()
CHANGED_UNITS=()

usage() {
    cat <<'EOF'
Usage: install.sh [options]

Installs or upgrades a Yappers relay and mailbox on this server.

  --domain NAME          The server's DNS name; its A/AAAA records must point here.
                         Without it the name is derived from the public IPv4 address,
                         such as 203-0-113-7.sslip.io.
  --ip ADDRESS           This server's public IPv4 address, when it sits behind NAT.
  --dns-suffix SUFFIX    sslip.io (default) or nip.io, for a name without --domain.
  --email ADDRESS        Contact address for Let's Encrypt (optional).
  --with-pkarr           Also run a pkarr server for address lookup on TCP 8443.
  --no-pkarr             Stop running the pkarr server.
  --no-push              Send no wake-up pushes: the mailbox keeps no push registration
                         and never calls the Yappers push gateway. Phones then fetch
                         new mail only while Yappers runs.
  --with-push            Wake phones through the push gateway again (the default).
  --mailbox-budget SIZE  The mailbox queue's disk budget, such as 40G or 500M (max 64G).
  --version TAG          Install from this Yappers release instead of the latest.
  --yes                  Do not ask before changing anything.
  -h, --help             Show this help.

A re-run without options upgrades with the options of the last run.
EOF
}

# -- Output -----------------------------------------------------------------------------------

say() { printf '==> %s\n' "$*"; }
note() { printf '    %s\n' "$*"; }
warn() { printf 'WARNING: %s\n' "$*" >&2; }
die() {
    printf 'ERROR: %s\n' "$*" >&2
    exit 1
}

on_error() {
    local status=$? line=$1
    # A subshell (a command or process substitution) only hands its status on; the main shell
    # reports what stopped it, once.
    if [[ $BASHPID != "$$" ]]; then
        exit "$status"
    fi
    printf 'ERROR: %s stopped at line %s (exit %s). ' "${SCRIPT_NAME:-install.sh}" "$line" "$status" >&2
    printf 'Nothing was deleted; fix the cause and run it again.\n' >&2
    exit "$status"
}

cleanup() {
    if [[ -n "$WORK_DIR" && -d "$WORK_DIR" ]]; then
        rm -rf -- "$WORK_DIR"
    fi
}

# -- Pure helpers (no system changes) ---------------------------------------------------------

# Prints SIZE (digits with an optional K, M, G or T suffix, binary units, such as 40G or
# 512MiB) in bytes; anything past MAX_MAILBOX_BUDGET prints as one byte more than it.
parse_size() {
    local text=${1^^} number multiplier=1
    text=${text%B}
    text=${text%I}
    if [[ ! $text =~ ^([0-9]{1,15})([KMGT]?)$ ]]; then
        return 1
    fi
    number=$((10#${BASH_REMATCH[1]}))
    case ${BASH_REMATCH[2]} in
        K) multiplier=1024 ;;
        M) multiplier=$((1024 * 1024)) ;;
        G) multiplier=$GIB ;;
        T) multiplier=$((GIB * 1024)) ;;
    esac
    if ((number > MAX_MAILBOX_BUDGET / multiplier)); then
        printf '%s\n' $((MAX_MAILBOX_BUDGET + 1))
    else
        printf '%s\n' $((number * multiplier))
    fi
}

# Prints BYTES as a short size, such as 40G or 512M.
format_size() {
    local bytes=$1
    if ((bytes % GIB == 0)); then
        printf '%sG\n' $((bytes / GIB))
    elif ((bytes % (1024 * 1024) == 0)); then
        printf '%sM\n' $((bytes / 1024 / 1024))
    else
        printf '%s\n' "$bytes"
    fi
}

valid_domain() {
    local name=$1
    ((${#name} <= 253)) || return 1
    [[ $name =~ ^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z][a-z0-9-]{0,61}[a-z0-9]$ ]]
}

valid_email() {
    [[ $1 =~ ^[A-Za-z0-9._%+-]+@([A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?\.)+[A-Za-z]{2,}$ ]]
}

valid_ipv4() {
    local IFS=. part
    local -a parts
    [[ $1 =~ ^[0-9]{1,3}(\.[0-9]{1,3}){3}$ ]] || return 1
    read -r -a parts <<<"$1"
    for part in "${parts[@]}"; do
        [[ $part == 0 || $part != 0* ]] || return 1
        ((10#$part <= 255)) || return 1
    done
}

# Whether IPv4 ADDRESS is no public address: private, shared (CGNAT), loopback, link-local,
# documentation or reserved.
private_ipv4() {
    local a b IFS=.
    read -r a b _ _ <<<"$1"
    ((a == 0 || a == 10 || a == 127 || a >= 224)) && return 0
    ((a == 100 && b >= 64 && b <= 127)) && return 0
    ((a == 169 && b == 254)) && return 0
    ((a == 172 && b >= 16 && b <= 31)) && return 0
    ((a == 192 && b == 168)) && return 0
    ((a == 192 && b == 0)) && return 0
    ((a == 198 && (b == 18 || b == 19))) && return 0
    return 1
}

# The name sslip.io and nip.io answer with ADDRESS: 203.0.113.7 -> 203-0-113-7.SUFFIX.
ip_name() {
    printf '%s.%s\n' "${1//./-}" "$2"
}

# Prints DATA, read from stdin, as unpadded base64url.
base64url() {
    base64 -w0 | tr '+/' '-_' | tr -d '=\n'
}

# Prints the server link for DOMAIN, the mailbox route file ROUTE_FILE and, when PKARR is 1,
# the pkarr relay: `yappers-server:` and the link's JSON as unpadded base64url. The route file
# is hub-mailbox's own JSON, whose strings (hex, socket addresses, URLs) hold no whitespace, so
# dropping all whitespace compacts it.
server_link() {
    local domain=$1 route_file=$2 pkarr=$3 route json
    local shape='^\{"endpoint_id":"[0-9a-f]{64}","direct_addresses":\[.*\],"relay_urls":\[.*\]\}$'
    route=$(tr -d ' \t\r\n' <"$route_file")
    [[ $route =~ $shape ]] || return 1
    json="{\"v\":1,\"relays\":[\"https://$domain\"],\"mailbox\":$route"
    if [[ $pkarr == 1 ]]; then
        json+=",\"pkarr\":\"https://$domain:$PKARR_PORT/pkarr\""
    fi
    json+="}"
    printf 'yappers-server:%s\n' "$(printf '%s' "$json" | base64url)"
}

# Prints the relay's config: its own ACME certificate (TLS-ALPN-01 on 443) for TLS_MODE acme,
# else the certificate certbot keeps in its cert directory.
relay_config() {
    local domain=$1 tls_mode=$2 email=$3
    cat <<EOF
# Written by deploy/selfhost/install.sh; a re-run rewrites it.
# Relay traffic on 443 (HTTPS and WebSocket), captive-portal checks on 80.
enable_relay = true
http_bind_addr = "[::]:80"
# QUIC address discovery on UDP $QUIC_PORT, beside the HTTPS listener.
enable_quic_addr_discovery = true
enable_metrics = true
metrics_bind_addr = "$RELAY_METRICS"
# Anyone may relay: other people reach your devices through it.
access = "everyone"

[tls]
EOF
    if [[ $tls_mode == acme ]]; then
        cat <<EOF
cert_mode = "LetsEncrypt"
hostname = "$domain"
contact = "$email"
cert_dir = "$RELAY_DATA/acme"
prod_tls = true
EOF
    else
        cat <<EOF
cert_mode = "Manual"
cert_dir = "$RELAY_DATA/certs"
EOF
    fi
    cat <<EOF

[limits]
accept_conn_limit = 100.0
accept_conn_burst = 200

[limits.client.rx]
bytes_per_second = 1048576
max_burst_bytes = 4194304
EOF
}

pkarr_config() {
    local domain=$1
    cat <<EOF
# Written by deploy/selfhost/install.sh; a re-run rewrites it.
# Writes are rate-limited per peer address with iroh-dns-server's built-in limit.
pkarr_put_rate_limit = "simple"

[https]
port = $PKARR_PORT
bind_addr = "::"
domains = ["$domain"]
cert_mode = "manual"

# DNS answers need a delegated zone; it listens on loopback only.
[dns]
port = $PKARR_DNS_PORT
bind_addr = "127.0.0.1"
default_soa = "$domain hostmaster.$domain 0 10800 3600 604800 3600"
default_ttl = 30
origins = ["$domain."]

[metrics]
disabled = false
bind_addr = "$PKARR_METRICS"

[mainline]
enabled = false

[zone_store]
max_batch_size = 65536
max_batch_time = "1s"
eviction = "30d"
eviction_interval = "10s"
EOF
}

# Prints the nftables table: per-address limits on new connections to the services' ports,
# which it also accepts. It changes nothing else; SSH and every other port stay as they were.
firewall_rules() {
    local pkarr=$1 web_ports="80, 443"
    if [[ $pkarr == 1 ]]; then
        web_ports+=", $PKARR_PORT"
    fi
    cat <<EOF
#!/usr/sbin/nft -f
# Written by deploy/selfhost/install.sh; loaded by $FIREWALL_UNIT.
table inet yappers {}
delete table inet yappers

table inet yappers {
    set web_v4 { type ipv4_addr; size 65536; flags dynamic, timeout; timeout 1m; }
    set web_v6 { type ipv6_addr; size 65536; flags dynamic, timeout; timeout 1m; }
    set quic_v4 { type ipv4_addr; size 65536; flags dynamic, timeout; timeout 1m; }
    set quic_v6 { type ipv6_addr; size 65536; flags dynamic, timeout; timeout 1m; }
    set mailbox_v4 { type ipv4_addr; size 65536; flags dynamic, timeout; timeout 1m; }
    set mailbox_v6 { type ipv6_addr; size 65536; flags dynamic, timeout; timeout 1m; }

    chain input {
        type filter hook input priority filter - 10; policy accept;
        tcp dport { $web_ports } ct state new update @web_v4 { ip saddr limit rate over 30/second burst 60 packets } drop
        tcp dport { $web_ports } ct state new update @web_v6 { ip6 saddr limit rate over 30/second burst 60 packets } drop
        udp dport $QUIC_PORT ct state new update @quic_v4 { ip saddr limit rate over 50/second burst 100 packets } drop
        udp dport $QUIC_PORT ct state new update @quic_v6 { ip6 saddr limit rate over 50/second burst 100 packets } drop
        udp dport $MAILBOX_PORT ct state new update @mailbox_v4 { ip saddr limit rate over 20/second burst 40 packets } drop
        udp dport $MAILBOX_PORT ct state new update @mailbox_v6 { ip6 saddr limit rate over 20/second burst 40 packets } drop
        tcp dport { $web_ports } accept
        udp dport { $QUIC_PORT, $MAILBOX_PORT } accept
    }
}
EOF
}

# -- System helpers ---------------------------------------------------------------------------

# Asks QUESTION on the terminal; --yes answers yes. Without a terminal, only --yes goes on.
confirm() {
    local answer
    ((ASSUME_YES)) && return 0
    if ! { : </dev/tty; } 2>/dev/null; then
        die "no terminal to ask on; re-run with --yes to go ahead"
    fi
    printf '%s [y/N] ' "$1" >/dev/tty
    read -r answer </dev/tty || return 1
    [[ $answer == y || $answer == Y || $answer == yes ]]
}

# Writes stdin to PATH with MODE, OWNER and GROUP when its content changed; returns 0 when it
# did, 1 when the file already held it. With BACKUP_STAMP set, a changed file is first copied to
# PATH.bak-BACKUP_STAMP.
write_file() {
    local path=$1 mode=$2 owner=$3 group=$4 temp
    temp=$(mktemp "$WORK_DIR/write.XXXXXX")
    cat >"$temp"
    if [[ -f $path ]] && cmp -s "$temp" "$path"; then
        chown "$owner:$group" "$path"
        chmod "$mode" "$path"
        return 1
    fi
    if [[ -n ${BACKUP_STAMP:-} && -f $path ]]; then
        cp -a -- "$path" "$path.bak-$BACKUP_STAMP"
    fi
    install -D -m "$mode" -o "$owner" -g "$group" "$temp" "$path.new"
    mv -f -- "$path.new" "$path"
    return 0
}

# write_file for a systemd unit; a changed one is reloaded and restarted later.
write_unit() {
    local name=$1
    if write_file "$UNIT_DIR/$name" 0644 root root; then
        CHANGED_UNITS+=("$name")
    fi
}

unit_changed() {
    local name=$1 changed
    for changed in "${CHANGED_UNITS[@]}"; do
        [[ $changed == "$name" ]] && return 0
    done
    return 1
}

require_root() {
    ((EUID == 0)) || die "run it as root: curl ... | sudo bash -s -- [options]"
}

check_os() {
    local id="" version_id=""
    [[ -r /etc/os-release ]] ||
        die "/etc/os-release is missing; Debian 12/13 or Ubuntu 22.04/24.04 needed"
    # shellcheck disable=SC1091
    id=$(. /etc/os-release && printf '%s' "${ID:-}")
    # shellcheck disable=SC1091
    version_id=$(. /etc/os-release && printf '%s' "${VERSION_ID:-}")
    case "$id:$version_id" in
        debian:12 | debian:13 | ubuntu:22.04 | ubuntu:24.04) ;;
        *) die "unsupported system '$id $version_id'; Debian 12/13 or Ubuntu 22.04/24.04 needed" ;;
    esac
    command -v systemctl >/dev/null || die "systemd is needed"
    case $(uname -m) in
        x86_64 | amd64) ARCH=x86_64 ;;
        aarch64 | arm64) ARCH=aarch64 ;;
        *) die "unsupported architecture $(uname -m); x86_64 or aarch64 needed" ;;
    esac
}

parse_args() {
    while (($#)); do
        case $1 in
            --domain) OPT_DOMAIN=${2:?--domain needs a name}; shift ;;
            --domain=*) OPT_DOMAIN=${1#*=} ;;
            --ip) OPT_IP=${2:?--ip needs an address}; shift ;;
            --ip=*) OPT_IP=${1#*=} ;;
            --dns-suffix) OPT_DNS_SUFFIX=${2:?--dns-suffix needs sslip.io or nip.io}; shift ;;
            --dns-suffix=*) OPT_DNS_SUFFIX=${1#*=} ;;
            --email) OPT_EMAIL=${2:?--email needs an address}; shift ;;
            --email=*) OPT_EMAIL=${1#*=} ;;
            --with-pkarr) OPT_PKARR=1 ;;
            --no-pkarr) OPT_PKARR=0 ;;
            --with-push) OPT_PUSH=1 ;;
            --no-push) OPT_PUSH=0 ;;
            --mailbox-budget) OPT_BUDGET=${2:?--mailbox-budget needs a size}; shift ;;
            --mailbox-budget=*) OPT_BUDGET=${1#*=} ;;
            --version) OPT_VERSION=${2:?--version needs a release tag}; shift ;;
            --version=*) OPT_VERSION=${1#*=} ;;
            --yes | -y) ASSUME_YES=1 ;;
            -h | --help) usage; exit 0 ;;
            *) usage >&2; die "unknown option: $1" ;;
        esac
        shift
    done
}

# Reads data, never shell code. Also used by yappers-server without re-deriving the name.
load_state() {
    local key value
    if [[ -r $STATE_FILE ]]; then
        while IFS='=' read -r key value; do
            case $key in
                DOMAIN) DOMAIN=$value ;;
                PUBLIC_IP) PUBLIC_IP=$value ;;
                DNS_SUFFIX) DNS_SUFFIX=$value ;;
                EMAIL) EMAIL=$value ;;
                WITH_PKARR) WITH_PKARR=$value ;;
                WITH_PUSH) WITH_PUSH=$value ;;
                MAILBOX_BUDGET) MAILBOX_BUDGET=$value ;;
                TLS_MODE) TLS_MODE=$value ;;
                RELEASES_REPO) RELEASES_REPO=$value ;;
            esac
        done <"$STATE_FILE"
    fi
}

# Reads the options of the last run, then lets this run's options override them.
merge_options() {
    load_state
    PREVIOUS_DOMAIN=$DOMAIN
    if [[ -n $OPT_DOMAIN ]]; then
        DOMAIN=${OPT_DOMAIN,,}
        DOMAIN=${DOMAIN%.}
        DNS_SUFFIX=""
    elif [[ -n $DNS_SUFFIX || -n $OPT_DNS_SUFFIX || -z $DOMAIN ]]; then
        # A name made from the address follows the address every run.
        DOMAIN=""
    fi
    [[ -n $OPT_IP ]] && PUBLIC_IP=$OPT_IP
    [[ -n $OPT_DNS_SUFFIX ]] && DNS_SUFFIX=${OPT_DNS_SUFFIX,,}
    [[ -n $OPT_EMAIL ]] && EMAIL=$OPT_EMAIL
    [[ -n $OPT_PKARR ]] && WITH_PKARR=$OPT_PKARR
    [[ -n $OPT_PUSH ]] && WITH_PUSH=$OPT_PUSH
    if [[ -n $OPT_BUDGET ]]; then
        MAILBOX_BUDGET=$(parse_size "$OPT_BUDGET") ||
            die "--mailbox-budget '$OPT_BUDGET' is no size such as 40G or 500M"
        ((MAILBOX_BUDGET >= 1 && MAILBOX_BUDGET <= MAX_MAILBOX_BUDGET)) ||
            die "--mailbox-budget must be at most 64G"
    fi
    if [[ -n $PUBLIC_IP ]]; then
        valid_ipv4 "$PUBLIC_IP" || die "--ip '$PUBLIC_IP' is no IPv4 address"
        ! private_ipv4 "$PUBLIC_IP" ||
            die "--ip $PUBLIC_IP is a private address; give the public one"
    fi
    case ${DNS_SUFFIX:-sslip.io} in
        sslip.io | nip.io) ;;
        *) die "--dns-suffix must be sslip.io or nip.io" ;;
    esac
    if [[ -n $EMAIL ]]; then
        valid_email "$EMAIL" || die "--email '$EMAIL' is no e-mail address"
    fi
    if [[ -n $DOMAIN ]]; then
        valid_domain "$DOMAIN" || die "--domain '$DOMAIN' is no DNS name"
    fi
    # The relay gets its own certificate (TLS-ALPN-01 on 443) when it can: iroh-relay needs a
    # contact address for that, and a pkarr server needs the certificate as files, which
    # certbot keeps. Once certbot keeps it, it stays the one source.
    if [[ $TLS_MODE != certbot ]]; then
        if [[ -n $EMAIL && $WITH_PKARR != 1 ]]; then
            TLS_MODE=acme
        else
            TLS_MODE=certbot
        fi
    fi
}

# Installs those of PACKAGES that are missing; prints nothing when none is.
install_packages() {
    local package missing=()
    for package in "$@"; do
        if ! dpkg-query -W -f='${Status}' "$package" 2>/dev/null |
            grep -q 'install ok installed'; then
            missing+=("$package")
        fi
    done
    ((${#missing[@]})) || return 0
    say "Installing ${missing[*]}"
    DEBIAN_FRONTEND=noninteractive apt-get update -qq
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends "${missing[@]}"
    INSTALLED+=("${missing[@]}")
}

# The IPv4 address this server reaches the internet from, as its routing table says: no
# packet leaves, and no outside service is asked.
route_ipv4() {
    { ip -4 route get 1.1.1.1 2>/dev/null || true; } |
        sed -n 's/.* src \([0-9.]*\).*/\1/p' | head -n 1
}

local_addresses() {
    { ip -o "$1" addr show scope global 2>/dev/null || true; } |
        awk '{ sub(/\/.*/, "", $4); print $4 }'
}

# Chooses the name without --domain: the public IPv4 address (--ip, else the one the routing
# table names) as an sslip.io or nip.io name, which those services resolve to the address.
derive_domain() {
    local address=$PUBLIC_IP
    if [[ -z $DOMAIN ]]; then
        if [[ -z $address ]]; then
            address=$(route_ipv4)
            [[ -n $address ]] || die "this server has no IPv4 route; give --domain"
            if private_ipv4 "$address"; then
                die "this server's address $address is private (it sits behind NAT); re-run with
       --ip <its public IPv4 address> or --domain <a name pointing at it>"
            fi
        fi
        DNS_SUFFIX=${DNS_SUFFIX:-sslip.io}
        DOMAIN=$(ip_name "$address" "$DNS_SUFFIX")
    fi
    if [[ -n $PREVIOUS_DOMAIN && $PREVIOUS_DOMAIN != "$DOMAIN" ]]; then
        warn "the server's name changes from $PREVIOUS_DOMAIN to $DOMAIN: devices that use it"
        warn "must add the new server link this run prints."
    fi
}

# Checks that every A and AAAA record of DOMAIN names this server (an address on one of its
# interfaces, or --ip), and that there is at least one.
check_dns() {
    local record found=0 bad=() mine4 mine6
    mine4=$(local_addresses -4)
    [[ -n $PUBLIC_IP ]] && mine4+=$'\n'"$PUBLIC_IP"
    mine6=$(local_addresses -6)
    while read -r record; do
        [[ $record =~ ^[0-9.]+$ ]] || continue
        found=1
        grep -qxF "$record" <<<"$mine4" || bad+=("$record (A)")
    done < <(dig +short +time=5 +tries=2 A "$DOMAIN" 2>/dev/null || true)
    while read -r record; do
        [[ $record =~ ^[0-9a-fA-F:]+$ && $record == *:* ]] || continue
        found=1
        grep -qxiF "$record" <<<"$mine6" || bad+=("$record (AAAA)")
    done < <(dig +short +time=5 +tries=2 AAAA "$DOMAIN" 2>/dev/null || true)
    ((found)) || die "$DOMAIN has no A or AAAA record yet. Add (DNS only, not proxied):
$(dns_records_to_add "$DOMAIN" "${PUBLIC_IP:-$(route_ipv4)}" "$mine6")
       and run again"
    if ((${#bad[@]})); then
        # shellcheck disable=SC2086 # one address per word
        die "$DOMAIN points at ${bad[*]}, which is not this server (its addresses:
$(printf '       %s\n' $mine4 $mine6))
       Fix the DNS records (every A/AAAA record must point here):
$(dns_records_to_add "$DOMAIN" "${PUBLIC_IP:-$(route_ipv4)}" "$mine6")
       or pass --ip <public IPv4> when this server sits behind NAT."
    fi
}

# Prints the A and AAAA records that would point NAME at IPV4 and the first of the IPv6
# addresses IPV6S (one per line), for an error message.
dns_records_to_add() {
    local name=$1 ipv4=$2 ipv6
    ipv6=$(head -n 1 <<<"$3")
    [[ -n $ipv4 ]] && printf '         %s  A     %s
' "$name" "$ipv4"
    [[ -n $ipv6 ]] && printf '         %s  AAAA  %s
' "$name" "$ipv6"
    return 0
}

# Prints `NAME PID` for each process listening on PROTO (tcp or udp) PORT; nothing for a free
# port.
port_owners() {
    local flag=-lntp
    [[ $1 == udp ]] && flag=-lnup
    { ss -H "$flag" 2>/dev/null || true; } |
        awk -v port=":$2" '{ if (substr($4, length($4) - length(port) + 1) == port) print $NF }' |
        grep -o '"[^"]*",pid=[0-9]*' | sed 's/^"\(.*\)",pid=/\1 /' | sort -u || true
}

# The systemd unit process PID runs in, or nothing.
process_unit() {
    { ps -o unit= -p "$1" 2>/dev/null || true; } | tr -d ' '
}

# Refuses a port another program holds: only this installer's own units may hold them already
# (a re-run), whatever their processes are called. Each SPEC is PROTO:PORT, or
# PROTO:PORT:UNIT[,UNIT...] naming the units that may hold that port; without SPECs, the
# self-host ports.
check_ports() {
    local spec proto port units owner name pid unit busy=() specs=("$@")
    if ((${#specs[@]} == 0)); then
        specs=(tcp:80 tcp:443 "udp:$QUIC_PORT" "udp:$MAILBOX_PORT" tcp:9090 tcp:9464)
        [[ $WITH_PKARR == 1 ]] && specs+=("tcp:$PKARR_PORT" tcp:9117 "udp:$PKARR_DNS_PORT")
    fi
    for spec in "${specs[@]}"; do
        proto=${spec%%:*}
        port=${spec#*:}
        units="$RELAY_UNIT,$MAILBOX_UNIT,$PKARR_UNIT"
        if [[ $port == *:* ]]; then
            units=${port#*:}
            port=${port%%:*}
        fi
        while read -r owner; do
            [[ -n $owner ]] || continue
            name=${owner% *}
            pid=${owner##* }
            unit=$(process_unit "$pid")
            case ",$units," in
                *",$unit,"*) ;;
                *) busy+=("$port/$proto: $name (pid $pid${unit:+, unit $unit})") ;;
            esac
        done < <(port_owners "$proto" "$port")
    done
    if ((${#busy[@]})); then
        die "other programs hold ports Yappers needs; stop them first:
$(printf '       %s\n' "${busy[@]}")"
    fi
}

# Prints the mailbox's byte budgets for queue budget BUDGET, as `store resolver recovery`: the
# resolver records and the recovery closures beside them get a quarter of it each, never below
# hub-mailbox's minimums (MIN_RESOLVER_BUDGET_BYTES, MIN_RECOVERY_BUDGET_BYTES in policy.rs).
mailbox_budgets() {
    local store=$1 resolver recovery
    resolver=$((store / 4))
    recovery=$((store / 4))
    ((resolver >= MIN_RESOLVER_BUDGET)) || resolver=$MIN_RESOLVER_BUDGET
    ((recovery >= MIN_RECOVERY_BUDGET)) || recovery=$MIN_RECOVERY_BUDGET
    printf '%s %s %s\n' "$store" "$resolver" "$recovery"
}

# The disk the mailbox wants for queue budget BUDGET: its file holds up to about twice its
# three byte budgets together.
mailbox_disk() {
    local store resolver recovery
    read -r store resolver recovery < <(mailbox_budgets "$1")
    printf '%s\n' $((2 * (store + resolver + recovery)))
}

check_disk() {
    local available
    available=$(df -B1 --output=avail /var/lib | tail -n 1 | tr -d ' ')
    if [[ -z $MAILBOX_BUDGET ]]; then
        # No budget chosen yet: 40G, or as much as a smaller disk holds with its other budgets
        # (a third of the free space), at least 1G.
        MAILBOX_BUDGET=$((available / 3 / GIB * GIB))
        ((MAILBOX_BUDGET > DEFAULT_MAILBOX_BUDGET)) && MAILBOX_BUDGET=$DEFAULT_MAILBOX_BUDGET
        ((MAILBOX_BUDGET >= GIB)) || MAILBOX_BUDGET=$GIB
    fi
    if ((available < $(mailbox_disk "$MAILBOX_BUDGET"))); then
        warn "the mailbox budget $(format_size "$MAILBOX_BUDGET") wants about"
        warn "$(format_size $(($(mailbox_disk "$MAILBOX_BUDGET") / GIB * GIB))) on disk with its"
        warn "other budgets; /var/lib has $(format_size $((available / GIB * GIB))) free. Lower"
        warn "it with --mailbox-budget."
    fi
}

ensure_user() {
    local user=$1 home=$2
    if ! id -u "$user" >/dev/null 2>&1; then
        useradd --system --user-group --home-dir "$home" --no-create-home \
            --shell /usr/sbin/nologin "$user"
    fi
}

prepare_accounts() {
    ensure_user "$RELAY_USER" "$RELAY_DATA"
    ensure_user "$MAILBOX_USER" "$MAILBOX_DATA"
    install -d -m 0755 -o root -g root "$CONF_DIR" "$OPT_DIR" "$OPT_DIR/releases" "$LIB_DIR"
    install -d -m 0700 -o "$RELAY_USER" -g "$RELAY_USER" "$RELAY_DATA" "$RELAY_DATA/certs"
    install -d -m 0700 -o "$MAILBOX_USER" -g "$MAILBOX_USER" "$MAILBOX_DATA"
    if [[ $WITH_PKARR == 1 ]]; then
        ensure_user "$PKARR_USER" "$PKARR_DATA"
        install -d -m 0700 -o "$PKARR_USER" -g "$PKARR_USER" "$PKARR_DATA" "$PKARR_DATA/cert_cache"
    fi
}

# Downloads URL to PATH over HTTPS.
fetch() {
    curl --proto '=https' --tlsv1.2 -fsSL --retry 3 --retry-delay 2 -o "$2" "$1"
}

# Keep a local installer for reinstall and the helpers it shares with the CLI. Download each
# script completely and check its syntax before replacing any installed helper.
install_cli() {
    local name base="https://raw.githubusercontent.com/$RELEASES_REPO/main/deploy/selfhost"
    for name in install.sh uninstall.sh time-sync.sh yappers-server; do
        fetch "$base/$name" "$WORK_DIR/$name" || return 1
        bash -n "$WORK_DIR/$name" || return 1
    done
    for name in install.sh uninstall.sh time-sync.sh; do
        write_file "$LIB_DIR/$name" 0755 root root <"$WORK_DIR/$name" || true
    done
    write_file "$SERVER_CLI" 0755 root root <"$WORK_DIR/yappers-server" || true
}

sha256_of() {
    sha256sum "$1" | awk '{ print $1 }'
}

# -- Binaries ---------------------------------------------------------------------------------

# Whether TAG looks like a release tag (v1.2.3, v1.2.3-rc.1): it names a folder under
# /opt/yappers/releases, so nothing else is taken.
valid_tag() {
    [[ $1 =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]]
}

# The release tag to install from: --version, else the latest published release.
release_tag() {
    local url tag
    if [[ -n $OPT_VERSION ]]; then
        valid_tag "$OPT_VERSION" || die "--version takes a release tag such as v0.1.0"
        printf '%s\n' "$OPT_VERSION"
        return
    fi
    url=$(curl --proto '=https' -fsSLI -o /dev/null -w '%{url_effective}' \
        "https://github.com/$RELEASES_REPO/releases/latest") ||
        die "could not reach github.com to find the latest Yappers release"
    [[ $url == */releases/tag/* ]] || die "$RELEASES_REPO has no published release yet"
    tag=${url##*/}
    valid_tag "$tag" || die "the latest release has an unexpected tag: $tag"
    printf '%s\n' "$tag"
}

# The release's file NAME, checked against its SHA256SUMS; prints its local path.
release_file() {
    local tag=$1 name=$2 expected
    expected=$(awk -v name="$name" '$2 == name || $2 == "*" name { print $1 }' \
        "$WORK_DIR/SHA256SUMS")
    [[ $expected =~ ^[0-9a-f]{64}$ ]] || die "release $tag lists no checksum for $name"
    fetch "https://github.com/$RELEASES_REPO/releases/download/$tag/$name" "$WORK_DIR/$name"
    [[ $(sha256_of "$WORK_DIR/$name") == "$expected" ]] ||
        die "$name of release $tag does not match its checksum; nothing was installed"
    printf '%s\n' "$WORK_DIR/$name"
}

RELEASE_TAG=""
RELEASE_DIR=""
MAILBOX_PREVIOUS=""
MAILBOX_UNIT_FILE=""
MAILBOX_POLICY_EXAMPLE=""

# Installs the release's binaries this server runs into /opt/yappers/releases/<tag>, each
# checked against the release's SHA256SUMS, with the mailbox's unit and example policy.
install_release() {
    local name binary names=(hub-mailbox iroh-relay)
    [[ $WITH_PKARR == 1 ]] && names+=(iroh-dns-server)
    RELEASE_DIR="$OPT_DIR/releases/$RELEASE_TAG"
    say "Fetching Yappers $RELEASE_TAG for $ARCH"
    fetch "https://github.com/$RELEASES_REPO/releases/download/$RELEASE_TAG/SHA256SUMS" \
        "$WORK_DIR/SHA256SUMS"
    MAILBOX_UNIT_FILE=$(release_file "$RELEASE_TAG" hub-mailbox.service)
    MAILBOX_POLICY_EXAMPLE=$(release_file "$RELEASE_TAG" hub-mailbox.example.toml)
    for name in "${names[@]}"; do
        if [[ ! -x $RELEASE_DIR/$name ]]; then
            binary=$(release_file "$RELEASE_TAG" "$name-linux-$ARCH")
            install -D -m 0755 -o root -g root "$binary" "$RELEASE_DIR/$name"
        fi
    done
    MAILBOX_PREVIOUS=$(readlink "$OPT_DIR/current" 2>/dev/null || true)
}

switch_mailbox() {
    local target=$1
    ln -sfn "$target" "$OPT_DIR/current.new"
    mv -Tf "$OPT_DIR/current.new" "$OPT_DIR/current"
}

# -- Configuration ----------------------------------------------------------------------------

write_relay() {
    local changed=0
    if relay_config "$DOMAIN" "$TLS_MODE" "$EMAIL" |
        write_file "$RELAY_CONF" 0640 root "$RELAY_USER"; then
        changed=1
    fi
    write_unit "$RELAY_UNIT" <<EOF
[Unit]
Description=Yappers relay (iroh-relay)
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=$RELAY_USER
Group=$RELAY_USER
ExecStart=$RELEASE_DIR/iroh-relay --config-path $RELAY_CONF
Environment=RUST_LOG=info
Restart=always
RestartSec=5s
UMask=0077
StateDirectory=yappers-relay
StateDirectoryMode=0700
LimitNOFILE=65536
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
NoNewPrivileges=true
PrivateDevices=true
PrivateTmp=true
ProtectClock=true
ProtectControlGroups=true
ProtectHome=true
ProtectHostname=true
ProtectKernelLogs=true
ProtectKernelModules=true
ProtectKernelTunables=true
ProtectSystem=strict
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK
RestrictNamespaces=true
RestrictRealtime=true
LockPersonality=true

[Install]
WantedBy=multi-user.target
EOF
    ((changed)) && CHANGED_UNITS+=("$RELAY_UNIT")
    return 0
}

# Prints the policy file SOURCE with its three byte budgets set from queue budget BUDGET.
budget_policy() {
    local source=$1 store resolver recovery policy key
    read -r store resolver recovery < <(mailbox_budgets "$2")
    policy=$(sed -e "s|^store_budget_bytes = .*|store_budget_bytes = $store|" \
        -e "s|^resolver_budget_bytes = .*|resolver_budget_bytes = $resolver|" \
        -e "s|^recovery_budget_bytes = .*|recovery_budget_bytes = $recovery|" "$source")
    for key in "store_budget_bytes = $store" "resolver_budget_bytes = $resolver" \
        "recovery_budget_bytes = $recovery"; do
        grep -qx "$key" <<<"$policy" || return 1
    done
    printf '%s\n' "$policy"
}

write_mailbox() {
    local policy="" command changed=0
    # A new policy file takes the release's example with this server's budgets; an existing
    # one keeps the operator's edits, and its budgets change only with --mailbox-budget.
    if [[ ! -f $MAILBOX_POLICY ]]; then
        policy=$(budget_policy "$MAILBOX_POLICY_EXAMPLE" "$MAILBOX_BUDGET") ||
            die "the release's mailbox policy example lacks a budget line"
    elif [[ -n $OPT_BUDGET ]]; then
        policy=$(budget_policy "$MAILBOX_POLICY" "$MAILBOX_BUDGET") ||
            die "$MAILBOX_POLICY lacks a budget line; restore it from the example"
    fi
    if [[ -n $policy ]] &&
        printf '%s\n' "$policy" | write_file "$MAILBOX_POLICY" 0640 root "$MAILBOX_USER"; then
        changed=1
    fi
    # The release's own unit, unchanged; the drop-in below gives it this server's flags.
    if write_file "$UNIT_DIR/$MAILBOX_UNIT" 0644 root root <"$MAILBOX_UNIT_FILE"; then
        changed=1
    fi
    command="$OPT_DIR/current/hub-mailbox --data-dir $MAILBOX_DATA --health-bind $MAILBOX_HEALTH"
    command+=" --bind-port $MAILBOX_PORT --config $MAILBOX_POLICY --relay-url https://$DOMAIN"
    command+=" --write-client-config $MAILBOX_DATA/mailbox-client.json --first-contact-work"
    [[ $WITH_PUSH == 1 ]] || command+=" --no-push"
    if write_file "$UNIT_DIR/$MAILBOX_UNIT.d/selfhost.conf" 0644 root root <<EOF; then
# Written by deploy/selfhost/install.sh: this server's mailbox flags.
[Unit]
After=$RELAY_UNIT
Wants=$RELAY_UNIT

[Service]
ExecStart=
ExecStart=$command
EOF
        changed=1
    fi
    ((changed)) && CHANGED_UNITS+=("$MAILBOX_UNIT")
    return 0
}

write_pkarr() {
    local changed=0
    if pkarr_config "$DOMAIN" | write_file "$PKARR_CONF" 0640 root "$PKARR_USER"; then
        changed=1
    fi
    write_unit "$PKARR_UNIT" <<EOF
[Unit]
Description=Yappers pkarr server (iroh-dns-server)
After=network-online.target $RELAY_UNIT
Wants=network-online.target

[Service]
Type=simple
User=$PKARR_USER
Group=$PKARR_USER
ExecStart=$RELEASE_DIR/iroh-dns-server --config $PKARR_CONF
Environment=RUST_LOG=info
Environment=IROH_DNS_DATA_DIR=$PKARR_DATA
Restart=always
RestartSec=5s
UMask=0077
StateDirectory=yappers-pkarr
StateDirectoryMode=0700
LimitNOFILE=65536
CapabilityBoundingSet=
AmbientCapabilities=
NoNewPrivileges=true
PrivateDevices=true
PrivateTmp=true
ProtectClock=true
ProtectControlGroups=true
ProtectHome=true
ProtectHostname=true
ProtectKernelLogs=true
ProtectKernelModules=true
ProtectKernelTunables=true
ProtectSystem=strict
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK
RestrictNamespaces=true
RestrictRealtime=true
LockPersonality=true

[Install]
WantedBy=multi-user.target
EOF
    ((changed)) && CHANGED_UNITS+=("$PKARR_UNIT")
    return 0
}

# Stops and disables the pkarr server after --no-pkarr; its data stays.
drop_pkarr() {
    if [[ -f $UNIT_DIR/$PKARR_UNIT ]]; then
        say "Stopping the pkarr server (its data in $PKARR_DATA stays)"
        systemctl disable --now "$PKARR_UNIT" >/dev/null 2>&1 || true
        rm -f -- "$UNIT_DIR/$PKARR_UNIT"
        CHANGED_UNITS+=("$PKARR_UNIT")
    fi
}

# -- Firewall ---------------------------------------------------------------------------------

open_ports() {
    local rule ruleset rules=(80/tcp 443/tcp "$QUIC_PORT/udp" "$MAILBOX_PORT/udp")
    [[ $WITH_PKARR == 1 ]] && rules+=("$PKARR_PORT/tcp")
    firewall_rules "$WITH_PKARR" >"$WORK_DIR/firewall.nft"
    nft -c -f "$WORK_DIR/firewall.nft" || die "nftables refused the rules; nothing was loaded"
    write_file "$FIREWALL_RULES" 0644 root root <"$WORK_DIR/firewall.nft" || true
    write_unit "$FIREWALL_UNIT" <<EOF
[Unit]
Description=Yappers self-host firewall rules (per-address limits on the service ports)
After=nftables.service
PartOf=nftables.service
Before=$RELAY_UNIT $MAILBOX_UNIT

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/sbin/nft -f $FIREWALL_RULES
ExecReload=/usr/sbin/nft -f $FIREWALL_RULES
ExecStop=-/usr/sbin/nft delete table inet yappers

[Install]
WantedBy=multi-user.target
EOF
    systemctl daemon-reload
    systemctl enable "$FIREWALL_UNIT" >/dev/null 2>&1
    systemctl restart "$FIREWALL_UNIT"
    # A firewall that drops by default must let the services' ports in as well.
    ruleset=$(nft list ruleset 2>/dev/null || true)
    if command -v ufw >/dev/null && ufw status 2>/dev/null | grep -q '^Status: active'; then
        for rule in "${rules[@]}"; do
            ufw allow "$rule" comment yappers >/dev/null
        done
        [[ $WITH_PKARR == 1 ]] || ufw delete allow "$PKARR_PORT/tcp" >/dev/null 2>&1 || true
        note "ufw: allowed ${rules[*]}"
    elif command -v firewall-cmd >/dev/null && firewall-cmd --state >/dev/null 2>&1; then
        for rule in "${rules[@]}"; do
            firewall-cmd --permanent --add-port="$rule" >/dev/null
        done
        firewall-cmd --reload >/dev/null
        note "firewalld: allowed ${rules[*]}"
    elif grep -Eq 'hook input .*policy drop' <<<"$ruleset"; then
        warn "another nftables table drops incoming traffic by default; make sure it lets in"
        warn "${rules[*]}"
    fi
}

# -- TLS --------------------------------------------------------------------------------------

write_cert_hook() {
    write_file "$CERT_DEPLOY_HOOK" 0755 root root <<EOF || true
#!/bin/sh
# Written by deploy/selfhost/install.sh. certbot runs it after it renews the certificate
# $CERTBOT_NAME: the relay (stopped by certbot's pre-hook, started by its post-hook) and the
# pkarr server read their copies.
set -eu
live=/etc/letsencrypt/live/$CERTBOT_NAME
domain=\$(sed -n 's/^DOMAIN=//p' $STATE_FILE)
relay="install -D -m 0600 -o $RELAY_USER -g $RELAY_USER"
\$relay "\$live/fullchain.pem" $RELAY_DATA/certs/default.crt
\$relay "\$live/privkey.pem" $RELAY_DATA/certs/default.key
if [ -d $PKARR_DATA/cert_cache ] && id -u $PKARR_USER >/dev/null 2>&1; then
    pkarr="install -m 0600 -o $PKARR_USER -g $PKARR_USER"
    \$pkarr "\$live/fullchain.pem" "$PKARR_DATA/cert_cache/\$domain.crt"
    \$pkarr "\$live/privkey.pem" "$PKARR_DATA/cert_cache/\$domain.key"
    systemctl try-restart $PKARR_UNIT
fi
EOF
}

# The certificate certbot keeps for DOMAIN: obtained with an HTTP-01 challenge on port 80, which
# the relay holds, so certbot stops it around every renewal (a few seconds every two months).
obtain_certificate() {
    local names account=(--register-unsafely-without-email)
    local lineage=/etc/letsencrypt/renewal/$CERTBOT_NAME.conf
    write_cert_hook
    if [[ -r $lineage ]]; then
        names=$(openssl x509 -noout -ext subjectAltName \
            -in "/etc/letsencrypt/live/$CERTBOT_NAME/cert.pem" 2>/dev/null |
            tr ',' '\n' | sed 's/^ *//' || true)
        if grep -qxF "DNS:$DOMAIN" <<<"$names"; then
            "$CERT_DEPLOY_HOOK"
            return 0
        fi
    fi
    [[ -n $EMAIL ]] && account=(--email "$EMAIL")
    say "Getting a Let's Encrypt certificate for $DOMAIN"
    systemctl stop "$RELAY_UNIT" 2>/dev/null || true
    # Under the same name, a certificate made for an earlier name is replaced only once the new
    # one is issued; until then the relay keeps serving the old one.
    certbot certonly --standalone --non-interactive --agree-tos "${account[@]}" \
        --cert-name "$CERTBOT_NAME" -d "$DOMAIN" --renew-with-new-domains \
        --pre-hook "systemctl stop $RELAY_UNIT" \
        --post-hook "systemctl start $RELAY_UNIT" \
        --deploy-hook "$CERT_DEPLOY_HOOK" ||
        die "Let's Encrypt gave no certificate for $DOMAIN. Check that the name points here and
       that TCP port 80 is reachable from the internet (provider firewalls included)."
    "$CERT_DEPLOY_HOOK"
}

# -- Services ---------------------------------------------------------------------------------

# Starts UNIT, or restarts it when its unit, config or binary changed.
start_unit() {
    local unit=$1
    systemctl enable "$unit" >/dev/null 2>&1
    if unit_changed "$unit" || [[ ${2:-} == restart ]]; then
        systemctl restart "$unit"
    else
        systemctl start "$unit"
    fi
}

# Waits up to SECONDS for COMMAND to succeed.
wait_for() {
    local seconds=$1
    shift
    while ((seconds > 0)); do
        "$@" >/dev/null 2>&1 && return 0
        sleep 2
        seconds=$((seconds - 2))
    done
    return 1
}

relay_healthy() {
    curl -fsS --max-time 5 --resolve "$DOMAIN:443:127.0.0.1" "https://$DOMAIN/healthz"
}

relay_captive_portal() {
    curl -fsS --max-time 5 -o /dev/null -w '%{http_code}' --resolve "$DOMAIN:80:127.0.0.1" \
        "http://$DOMAIN/generate_204" | grep -qx 204
}

pkarr_healthy() {
    curl -fsS --max-time 5 --resolve "$DOMAIN:$PKARR_PORT:127.0.0.1" \
        "https://$DOMAIN:$PKARR_PORT/healthcheck"
}

mailbox_ready() {
    curl -fsS --max-time 5 "http://$MAILBOX_HEALTH/health/ready"
}

start_relay() {
    start_unit "$RELAY_UNIT"
    say "Waiting for the relay's certificate and HTTPS (up to 3 minutes)"
    if ! wait_for 180 relay_healthy; then
        journalctl -u "$RELAY_UNIT" -n 30 --no-pager >&2 || true
        die "the relay does not answer https://$DOMAIN/healthz. Check that $DOMAIN points here and
       that TCP 80 and 443 are reachable from the internet (provider firewalls included)."
    fi
    wait_for 20 relay_captive_portal ||
        warn "the relay's plain-HTTP check on port 80 does not answer"
}

start_pkarr() {
    start_unit "$PKARR_UNIT"
    if ! wait_for 60 pkarr_healthy; then
        journalctl -u "$PKARR_UNIT" -n 30 --no-pager >&2 || true
        die "the pkarr server does not answer on https://$DOMAIN:$PKARR_PORT"
    fi
}

# Starts the mailbox on the new release. A store the new release refuses (no migrations before
# v1) puts the previous release back, so the mailbox keeps running, and says what to do; the
# data is never touched.
start_mailbox() {
    local target="releases/$RELEASE_TAG" restart=""
    [[ $MAILBOX_PREVIOUS != "$target" ]] && restart=restart
    switch_mailbox "$target"
    start_unit "$MAILBOX_UNIT" "$restart"
    if wait_for 120 mailbox_ready; then
        return 0
    fi
    if journalctl -u "$MAILBOX_UNIT" -n 50 --no-pager 2>/dev/null |
        grep -q 'unsupported mailbox schema'; then
        if [[ -n $MAILBOX_PREVIOUS && $MAILBOX_PREVIOUS != "$target" ]]; then
            switch_mailbox "$MAILBOX_PREVIOUS"
            systemctl restart "$MAILBOX_UNIT" || true
            note "The mailbox keeps running on ${MAILBOX_PREVIOUS#releases/}."
        fi
        die "hub-mailbox $RELEASE_TAG cannot open the mailbox store of the previous release
       (there are no store migrations before v1). To upgrade, give up the queued messages:
         systemctl stop $MAILBOX_UNIT
         mv $MAILBOX_DATA/mailbox.redb $MAILBOX_DATA/mailbox.redb.old
       keep endpoint.key and service.mode, and run this installer again. Devices register
       with the same mailbox again by themselves; senders resend what they still hold."
    fi
    journalctl -u "$MAILBOX_UNIT" -n 30 --no-pager >&2 || true
    die "the mailbox is not ready (http://$MAILBOX_HEALTH/health/ready)"
}

# Removes the binaries of releases older than the one before this one; the mailbox may go back
# to the one before (see start_mailbox). Binaries only: no data lives there.
prune_releases() {
    local dir name keep_previous=${MAILBOX_PREVIOUS#releases/}
    for dir in "$OPT_DIR"/releases/*/; do
        [[ -d $dir ]] || continue
        name=$(basename "$dir")
        [[ $name == "$RELEASE_TAG" || $name == "$keep_previous" ]] && continue
        rm -rf -- "${dir%/}"
    done
}

save_state() {
    write_file "$STATE_FILE" 0644 root root <<EOF || true
# The options of the last deploy/selfhost/install.sh run; a re-run starts from them.
DOMAIN=$DOMAIN
PUBLIC_IP=$PUBLIC_IP
DNS_SUFFIX=$DNS_SUFFIX
EMAIL=$EMAIL
WITH_PKARR=$WITH_PKARR
WITH_PUSH=$WITH_PUSH
MAILBOX_BUDGET=$MAILBOX_BUDGET
TLS_MODE=$TLS_MODE
RELEASES_REPO=$RELEASES_REPO
EOF
}

print_result() {
    local route link
    route=$(tr -d ' \t\r\n' <"$MAILBOX_DATA/mailbox-client.json")
    link=$(server_link "$DOMAIN" "$MAILBOX_DATA/mailbox-client.json" "$WITH_PKARR") ||
        die "the mailbox route file $MAILBOX_DATA/mailbox-client.json is not as expected"
    printf '%s\n' "$link" | write_file "$SERVER_LINK_FILE" 0644 root root || true
    if [[ $route != *"https://$DOMAIN"* ]]; then
        warn "the mailbox route names no relay https://$DOMAIN yet; run the installer again"
    fi
    printf '\n'
    say "Done. Yappers runs on $DOMAIN."
    note "Relay URL:     https://$DOMAIN"
    [[ $WITH_PKARR == 1 ]] && note "pkarr relay:   https://$DOMAIN:$PKARR_PORT/pkarr"
    note "Mailbox route: $route"
    printf '\n'
    note "Server link (in Yappers: Settings, Relays, Add your server):"
    printf '\n%s\n\n' "$link"
    note "Show the link again, with a terminal QR code: sudo yappers-server link"
    note "Back up $MAILBOX_DATA/endpoint.key: it is the mailbox's identity."
}

main() {
    trap 'on_error $LINENO' ERR
    trap cleanup EXIT
    parse_args "$@"
    require_root
    check_os
    merge_options
    WORK_DIR=$(mktemp -d /tmp/yappers-selfhost.XXXXXX)
    # Only what the checks need comes before the question: curl, ss and dig.
    install_packages ca-certificates curl iproute2 bind9-dnsutils
    derive_domain
    say "Checking that $DOMAIN points at this server"
    check_dns
    check_ports
    check_disk

    RELEASE_TAG=$(release_tag)
    [[ $RELEASE_TAG =~ ^v[0-9A-Za-z.+-]+$ ]] ||
        die "'$RELEASE_TAG' is no release tag such as v0.1.0"

    say "About to set up Yappers $RELEASE_TAG on $DOMAIN:"
    note "relay (iroh-relay): TCP 80, 443 and UDP $QUIC_PORT"
    note "mailbox (hub-mailbox): UDP $MAILBOX_PORT, budget $(format_size "$MAILBOX_BUDGET")"
    [[ $WITH_PKARR == 1 ]] && note "pkarr server (iroh-dns-server): TCP $PKARR_PORT"
    if [[ $TLS_MODE == acme ]]; then
        note "TLS: the relay gets its Let's Encrypt certificate itself"
    else
        note "TLS: certbot gets the Let's Encrypt certificate and renews it"
    fi
    note "Time: four public NTP sources, a forced resync every ten minutes, source/offset in the journal."
    note "Using Let's Encrypt means accepting its Subscriber Agreement."
    if ! confirm "Go ahead?"; then
        ((${#INSTALLED[@]} == 0)) || die "stopped; only ${INSTALLED[*]} were installed, for the
       checks; nothing else was changed"
        die "nothing was changed"
    fi

    local packages=(tar nftables qrencode)
    command -v chronyc >/dev/null 2>&1 || packages+=(systemd-timesyncd)
    [[ $TLS_MODE == certbot ]] && packages+=(certbot)
    install_packages "${packages[@]}"
    prepare_accounts
    install_release
    install_cli
    bash "$LIB_DIR/time-sync.sh" install || warn "time sync is not set up; the mailbox answers no time until the clock is synced"
    save_state
    write_relay
    write_mailbox
    if [[ $WITH_PKARR == 1 ]]; then
        write_pkarr
    else
        drop_pkarr
    fi
    open_ports
    systemctl daemon-reload
    if [[ $TLS_MODE == certbot ]]; then
        obtain_certificate
    fi
    start_relay
    [[ $WITH_PKARR == 1 ]] && start_pkarr
    start_mailbox
    prune_releases
    print_result
}

if [[ ${YAPPERS_SELFHOST_LIBRARY:-0} != 1 ]]; then
    main "$@"
fi
