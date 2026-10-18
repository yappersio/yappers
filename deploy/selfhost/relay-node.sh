#!/usr/bin/env bash
# Yappers relay node: turns a fresh Debian 12/13 or Ubuntu 22.04/24.04 VPS (x86_64 or aarch64)
# into a node with the layout of the project's hand-built EU node: iroh-relay on 80/443 and UDP
# 7842, iroh-dns-server (pkarr) on 127.0.0.1:8444 behind nginx on 8443 with per-IP limits,
# certbot standalone with stop/start hooks, time sync and, with --with-mailbox, hub-mailbox.
# Re-run it to upgrade in place: changed configs are kept as <file>.bak-<stamp>, replaced
# binaries as <binary>.prev-<stamp>, and no data is deleted. See deploy/selfhost/README.md.
#
#   sudo bash relay-node.sh --domain us-1.relay.yappers.io --email ops@yappers.io --with-mailbox
#
# It needs install.sh and time-sync.sh beside it (copy the whole deploy/selfhost folder) and
# reuses their helpers. Everything runs from main() at the end.

set -Eeuo pipefail
umask 022

NODE_HERE=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=deploy/selfhost/install.sh
YAPPERS_SELFHOST_LIBRARY=1 source "$NODE_HERE/install.sh"
SCRIPT_NAME=relay-node.sh

# -- Layout (the EU node's) -------------------------------------------------------------------

NODE_STATE=$CONF_DIR/relay-node.conf
BIN_DIR=/usr/local/bin
RELAY_UNIT=iroh-relay.service
PKARR_UNIT=iroh-dns-server.service
MAILBOX_UNIT=hub-mailbox.service
NGINX_UNIT=nginx.service
RELAY_USER=iroh-relay
PKARR_USER=iroh-dns
MAILBOX_USER=hub-mailbox
RELAY_CONF=/etc/iroh-relay/config.toml
RELAY_CERTS=/etc/iroh-relay/certs
PKARR_CONF=/etc/iroh-dns-server/config.toml
PKARR_DATA=/var/lib/iroh-dns-server
PKARR_HTTP_PORT=8444
PKARR_METRICS=127.0.0.1:9091
MAILBOX_DATA=/var/lib/hub-mailbox
MAILBOX_POLICY=/etc/hub-mailbox/policy.toml
MAILBOX_DROPIN=$UNIT_DIR/$MAILBOX_UNIT.d/policy.conf
NGINX_LIMITS=/etc/nginx/conf.d/yappers-pkarr-limits.conf
NGINX_SITE=/etc/nginx/sites-available/yappers-pkarr
NGINX_ENABLED=/etc/nginx/sites-enabled
LIVE=/etc/letsencrypt/live
HOOKS=/etc/letsencrypt/renewal-hooks
BUILD_ROOT=/root/yappers-build
# Where the run stages downloads and builds; not /tmp, which may be noexec.
WORK_PARENT=/root
# The relay and pkarr server version; a source build refuses a Cargo.lock with another iroh-relay.
IROH_SERVERS_VERSION=1.3.0
RUST_TOOLCHAIN_FALLBACK=1.91.0
# A build wants this much memory with swap; below it the script adds a swap file.
BUILD_MEMORY_KIB=$((6 * 1024 * 1024))
SWAP_FILE=/swapfile-yappers
SSHD_DROPIN=/etc/ssh/sshd_config.d/10-yappers-harden.conf
BASE_FIREWALL=/etc/nftables.conf
# A pkarr key no one publishes: a GET through nginx answers 404 when the chain works.
PKARR_PROBE_KEY=yryyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy

# -- Options ----------------------------------------------------------------------------------

OPT_ALIASES=""
OPT_MAILBOX=""
OPT_BINARIES=""
OPT_SOURCE_REPO=""
OPT_HARDEN=""
ALIASES=""
HARDEN=0
WITH_MAILBOX=0
BINARIES=release
SOURCE_REPO="https://github.com/$RELEASES_REPO.git"
STAMP=""
STAGE_DIR=""
POLICY_EXAMPLE=""
NODE_IPV4=""

node_usage() {
    cat <<'EOF'
Usage: relay-node.sh [options]

Sets up or upgrades a Yappers relay node (relay, pkarr behind nginx, optional mailbox).

  --domain NAME          The node's name; its A/AAAA records must point here. Project
                         nodes are <region>-<n>.relay.yappers.io, such as us-1.
  --alias NAME           Another name on the same certificate and nginx (repeatable).
  --email ADDRESS        Contact address for Let's Encrypt (optional).
  --ip ADDRESS           This server's public IPv4 address, when it sits behind NAT.
  --with-mailbox         Also run hub-mailbox (UDP 7843) with /etc/hub-mailbox/policy.toml.
  --no-mailbox           Stop running the mailbox; its data stays.
  --mailbox-budget SIZE  The mailbox queue's disk budget, such as 16G (max 64G).
  --binaries MODE        release (default): this repository's release (or --version);
                         build: the relay and pkarr server from crates.io, built here;
                         build:<git-ref> or build:<source.tar.gz>: those and, with
                         --with-mailbox, hub-mailbox from the Yappers source;
                         dir:<folder>: ready binaries (iroh-relay, iroh-dns-server,
                         hub-mailbox, hub-mailbox.example.toml), e.g. from a node of the same OS.
  --version TAG          The release to install in release mode.
  --source-repo URL      The git repository build:<git-ref> clones.
  --harden               Also lock the host down: SSH by key only (when root has a key)
                         and a default-drop firewall that lets in SSH and the node.
  --no-harden            Stop managing that (nothing is undone).
  --yes                  Do not ask before changing anything.
  -h, --help             Show this help.

A re-run without options upgrades with the options of the last run.
EOF
}

# -- Pure helpers -----------------------------------------------------------------------------

# A name under yappers.io must be <region>-<n>.relay.yappers.io (or one of the older names).
valid_node_name() {
    local name=$1
    valid_domain "$name" || return 1
    case $name in
        relay1.yappers.io) return 0 ;;
        *.yappers.io | yappers.io) [[ $name =~ ^[a-z]{2,8}-[1-9][0-9]*\.relay\.yappers\.io$ ]] ;;
        *) return 0 ;;
    esac
}

# Whether version A is at least version B.
version_at_least() {
    printf '%s\n%s\n' "$2" "$1" | sort -V -C
}

# The version of PACKAGE in the Cargo.lock LOCK.
lock_version() {
    awk -v name="$2" '$0 == "name = \"" name "\"" { getline; gsub(/^version = "|"$/, ""); print; exit }' "$1"
}

# The rust toolchain channel the source tree ROOT pins.
source_toolchain() {
    local channel=""
    [[ -r $1/rust-toolchain.toml ]] &&
        channel=$(sed -n 's/^channel *= *"\([^"]*\)".*/\1/p' "$1/rust-toolchain.toml" | head -n 1)
    printf '%s\n' "${channel:-$RUST_TOOLCHAIN_FALLBACK}"
}

valid_binaries() {
    [[ $1 == release || $1 == build || $1 =~ ^(build|dir):[^[:space:]]+$ ]]
}

# The CPU an ELF binary is built for (x86_64, aarch64, or another e_machine number), from
# its header: the magic, then e_machine, little-endian, at byte 18.
elf_arch() {
    local magic machine
    magic=$(od -An -tx1 -N4 "$1" 2>/dev/null | tr -d ' \n')
    [[ $magic == 7f454c46 ]] || { printf 'not-elf\n'; return 0; }
    machine=$(od -An -tu2 -j18 -N2 --endian=little "$1" | tr -d ' ')
    case $machine in
        62) printf 'x86_64\n' ;;
        183) printf 'aarch64\n' ;;
        *) printf 'machine-%s\n' "$machine" ;;
    esac
}

# Memory with swap in KiB, from MEMINFO (default /proc/meminfo).
memory_kib() {
    awk '$1 == "MemTotal:" || $1 == "SwapTotal:" { sum += $2 } END { print sum + 0 }' "${1:-/proc/meminfo}"
}

# Cargo jobs for KIB of memory with swap: one per 2 GiB, at least one, at most the CPUs.
build_jobs() {
    local jobs=$(($1 / (2 * 1024 * 1024))) cpus=${2:-$(nproc 2>/dev/null || printf 1)}
    ((jobs >= 1)) || jobs=1
    ((jobs <= cpus)) || jobs=$cpus
    printf '%s\n' "$jobs"
}

# The GiB of swap to add so KIB of memory with swap reaches BUILD_MEMORY_KIB, when the disk
# has AVAILABLE bytes for it and 2 GiB more; 0 when none is needed or it does not fit.
swap_to_add_gib() {
    local kib=$1 available=$2 gib
    ((kib < BUILD_MEMORY_KIB)) || { printf '0\n'; return 0; }
    gib=$(((BUILD_MEMORY_KIB - kib + 1024 * 1024 - 1) / (1024 * 1024)))
    if ((available < (gib + 2) * GIB)); then
        printf '0\n'
    else
        printf '%s\n' "$gib"
    fi
}

# Whether root can log in with a key: an authorized_keys line naming a key type.
root_has_ssh_key() {
    grep -Eqs '^[^#]*(ssh-(ed25519|rsa|dss)|ecdsa-sha2-[a-z0-9-]+|sk-[a-z0-9@.-]+) [A-Za-z0-9+/=]+' \
        "${1:-/root/.ssh/authorized_keys}"
}

harden_sshd_config() {
    cat <<'EOF'
# Written by deploy/selfhost/relay-node.sh --harden: SSH by key only.
PasswordAuthentication no
KbdInteractiveAuthentication no
PermitRootLogin prohibit-password
EOF
}

# The base firewall --harden loads: input dropped by default but established traffic,
# loopback, ICMP, SSH on SSH_PORT (30 new connections a minute per source) and the node's
# ports (with MAILBOX 1, the mailbox's too). Forwarding and output stay open. The node's own
# per-source limits stay in the `inet yappers` table.
base_firewall_rules() {
    local ssh_port=$1 mailbox=$2 udp="$QUIC_PORT"
    [[ $mailbox == 1 ]] && udp+=", $MAILBOX_PORT"
    cat <<EOF
#!/usr/sbin/nft -f
# Written by deploy/selfhost/relay-node.sh --harden; a re-run rewrites it.
table inet filter {}
delete table inet filter

table inet filter {
    set ssh_v4 { type ipv4_addr; size 65535; flags dynamic, timeout; timeout 2m; }
    set ssh_v6 { type ipv6_addr; size 65535; flags dynamic, timeout; timeout 2m; }

    chain input {
        type filter hook input priority filter; policy drop;
        ct state established,related accept
        ct state invalid drop
        iifname "lo" accept
        meta l4proto icmp limit rate 50/second accept
        meta l4proto ipv6-icmp accept
        tcp dport $ssh_port ct state new update @ssh_v4 { ip saddr limit rate over 30/minute burst 30 packets } drop
        tcp dport $ssh_port ct state new update @ssh_v6 { ip6 saddr limit rate over 30/minute burst 30 packets } drop
        tcp dport $ssh_port accept
        tcp dport { 80, 443, $PKARR_PORT } accept
        udp dport { $udp } accept
    }
    chain forward {
        type filter hook forward priority filter; policy accept;
    }
    chain output {
        type filter hook output priority filter; policy accept;
    }
}
EOF
}

node_relay_config() {
    cat <<EOF
# Written by deploy/selfhost/relay-node.sh (iroh-relay $IROH_SERVERS_VERSION); a re-run rewrites it.
enable_relay = true
http_bind_addr = "[::]:80"
enable_quic_addr_discovery = true
enable_metrics = true
metrics_bind_addr = "$RELAY_METRICS"

[tls]
https_bind_addr = "[::]:443"
quic_bind_addr = "[::]:$QUIC_PORT"
hostname = "$1"
cert_mode = "Manual"
manual_cert_path = "$RELAY_CERTS/default.crt"
manual_key_path = "$RELAY_CERTS/default.key"

[limits]
accept_conn_limit = 100.0
accept_conn_burst = 200

[limits.client.rx]
bytes_per_second = 1048576
max_burst_bytes = 4194304
EOF
}

# The pkarr server for DOMAIN at IPV4: plain HTTP on loopback behind nginx, its own write limit
# off (nginx limits per IP), DNS on loopback only (no NS delegation).
node_pkarr_config() {
    local domain=$1 ipv4=$2
    cat <<EOF
# Written by deploy/selfhost/relay-node.sh; a re-run rewrites it.
# Plain HTTP on 127.0.0.1:$PKARR_HTTP_PORT behind nginx (TLS + per-IP limits on $PKARR_PORT).
pkarr_put_rate_limit = "disabled"
data_dir = "$PKARR_DATA"

[http]
port = $PKARR_HTTP_PORT
bind_addr = "127.0.0.1"

[dns]
port = $PKARR_DNS_PORT
bind_addr = "127.0.0.1"
default_soa = "$domain. hostmaster.$domain. 0 10800 3600 604800 3600"
default_ttl = 30
origins = ["$domain.", "."]
rr_a = "$ipv4"

[zone_store]
max_batch_size = 1024
max_batch_time = "1s"
eviction = "30days"
eviction_interval = "10m"

[metrics]
disabled = false
bind_addr = "$PKARR_METRICS"
EOF
}

node_nginx_limits() {
    cat <<'EOF'
# Written by deploy/selfhost/relay-node.sh. pkarr per client IP: writes 1/s with a burst of 60
# (many devices starting behind one IP), reads 10/s with a burst of 100.
map $request_method $yappers_pkarr_put_key { PUT $binary_remote_addr; default ""; }
map $request_method $yappers_pkarr_get_key { PUT ""; default $binary_remote_addr; }
limit_req_zone $yappers_pkarr_put_key zone=yappers_pkarr_put:10m rate=1r/s;
limit_req_zone $yappers_pkarr_get_key zone=yappers_pkarr_get:10m rate=10r/s;
EOF
}

# The nginx site for DOMAIN with server names NAMES; NGINX_VERSION picks the http2 syntax
# (`http2 on;` needs nginx 1.25.1: Debian 13 has it, Debian 12 and Ubuntu do not).
node_nginx_site() {
    local domain=$1 names=$2 version=$3 listen=ssl http2_line="    http2 on;"
    if ! version_at_least "$version" 1.25.1; then
        listen="ssl http2"
        http2_line=""
    fi
    cat <<EOF
# Written by deploy/selfhost/relay-node.sh; a re-run rewrites it.
server {
    listen $PKARR_PORT $listen;
    listen [::]:$PKARR_PORT $listen;
${http2_line:+$http2_line
}    server_name $names;
    ssl_certificate $LIVE/$domain/fullchain.pem;
    ssl_certificate_key $LIVE/$domain/privkey.pem;
    ssl_protocols TLSv1.2 TLSv1.3;
    client_max_body_size 2k;
    access_log off;
    location / {
        limit_req zone=yappers_pkarr_put burst=60 nodelay;
        limit_req zone=yappers_pkarr_get burst=100 nodelay;
        limit_req_status 429;
        proxy_pass http://127.0.0.1:$PKARR_HTTP_PORT;
        proxy_http_version 1.1;
        proxy_set_header Host \$host;
        proxy_set_header X-Forwarded-For \$remote_addr;
    }
}
EOF
}

# The certbot hooks: KIND (pre, post, deploy-relay, deploy-nginx) for DOMAIN.
node_hook() {
    local kind=$1 domain=$2 live="$LIVE/$2"
    printf '#!/bin/sh\n# Written by deploy/selfhost/relay-node.sh for %s.\n' "$domain"
    case $kind in
        pre) printf 'systemctl stop %s || true\n' "$RELAY_UNIT" ;;
        post) printf 'systemctl start %s || true\n' "$RELAY_UNIT" ;;
        deploy-relay)
            printf 'install -m 640 -o %s -g %s %s/fullchain.pem %s/default.crt\n' \
                "$RELAY_USER" "$RELAY_USER" "$live" "$RELAY_CERTS"
            printf 'install -m 640 -o %s -g %s %s/privkey.pem %s/default.key\n' \
                "$RELAY_USER" "$RELAY_USER" "$live" "$RELAY_CERTS"
            ;;
        deploy-nginx) printf 'systemctl reload nginx || true\n' ;;
    esac
}

node_relay_unit() {
    cat <<EOF
[Unit]
Description=Yappers relay (iroh-relay)
After=network-online.target
Wants=network-online.target

[Service]
User=$RELAY_USER
Group=$RELAY_USER
ExecStart=$BIN_DIR/iroh-relay --config-path $RELAY_CONF
Restart=always
RestartSec=2
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
LimitNOFILE=65536
Environment=RUST_LOG=info

[Install]
WantedBy=multi-user.target
EOF
}

node_pkarr_unit() {
    cat <<EOF
[Unit]
Description=Yappers pkarr server (iroh-dns-server)
After=network-online.target
Wants=network-online.target

[Service]
User=$PKARR_USER
Group=$PKARR_USER
ExecStart=$BIN_DIR/iroh-dns-server --config $PKARR_CONF
Restart=always
RestartSec=2
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=$PKARR_DATA
PrivateTmp=true
LimitNOFILE=65536
Environment=RUST_LOG=info

[Install]
WantedBy=multi-user.target
EOF
}

# The mailbox's base unit (as on the EU node) and its drop-in with this node's flags: homed on
# this node's relay, with the policy file.
node_mailbox_unit() {
    cat <<EOF
[Unit]
Description=Yappers mailbox (offline delivery for friend requests, DMs and Spaces)
After=network-online.target $RELAY_UNIT
Wants=network-online.target

[Service]
User=$MAILBOX_USER
Group=$MAILBOX_USER
ExecStart=$BIN_DIR/hub-mailbox --data-dir $MAILBOX_DATA --write-client-config $MAILBOX_DATA/mailbox-client.json --bind-port $MAILBOX_PORT
Restart=always
RestartSec=2
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=$MAILBOX_DATA
PrivateTmp=true
LimitNOFILE=65536
Environment=RUST_LOG=info

[Install]
WantedBy=multi-user.target
EOF
}

node_mailbox_dropin() {
    cat <<EOF
# Written by deploy/selfhost/relay-node.sh: this node's mailbox flags.
[Service]
ExecStart=
ExecStart=$BIN_DIR/hub-mailbox --data-dir $MAILBOX_DATA --write-client-config $MAILBOX_DATA/mailbox-client.json --bind-port $MAILBOX_PORT --config $MAILBOX_POLICY --relay-url https://$1
EOF
}

# The ports this node holds, as check_ports specs.
node_port_specs() {
    printf '%s\n' "tcp:80:$RELAY_UNIT" "tcp:443:$RELAY_UNIT" "udp:$QUIC_PORT:$RELAY_UNIT" \
        "tcp:${RELAY_METRICS##*:}:$RELAY_UNIT" "tcp:$PKARR_PORT:$NGINX_UNIT" \
        "tcp:$PKARR_HTTP_PORT:$PKARR_UNIT" "tcp:${PKARR_METRICS##*:}:$PKARR_UNIT" \
        "tcp:$PKARR_DNS_PORT:$PKARR_UNIT" "udp:$PKARR_DNS_PORT:$PKARR_UNIT"
    if [[ $WITH_MAILBOX == 1 ]]; then
        printf '%s\n' "udp:$MAILBOX_PORT:$MAILBOX_UNIT" "tcp:${MAILBOX_HEALTH##*:}:$MAILBOX_UNIT"
    fi
}

# -- Options and state ------------------------------------------------------------------------

node_parse_args() {
    while (($#)); do
        case $1 in
            --domain) OPT_DOMAIN=${2:?--domain needs a name}; shift ;;
            --domain=*) OPT_DOMAIN=${1#*=} ;;
            --alias) OPT_ALIASES+=" ${2:?--alias needs a name}"; shift ;;
            --alias=*) OPT_ALIASES+=" ${1#*=}" ;;
            --email) OPT_EMAIL=${2:?--email needs an address}; shift ;;
            --email=*) OPT_EMAIL=${1#*=} ;;
            --ip) OPT_IP=${2:?--ip needs an address}; shift ;;
            --ip=*) OPT_IP=${1#*=} ;;
            --with-mailbox) OPT_MAILBOX=1 ;;
            --no-mailbox) OPT_MAILBOX=0 ;;
            --mailbox-budget) OPT_BUDGET=${2:?--mailbox-budget needs a size}; shift ;;
            --mailbox-budget=*) OPT_BUDGET=${1#*=} ;;
            --binaries) OPT_BINARIES=${2:?--binaries needs release, build, build:<ref> or dir:<path>}; shift ;;
            --binaries=*) OPT_BINARIES=${1#*=} ;;
            --version) OPT_VERSION=${2:?--version needs a release tag}; shift ;;
            --version=*) OPT_VERSION=${1#*=} ;;
            --source-repo) OPT_SOURCE_REPO=${2:?--source-repo needs a URL}; shift ;;
            --source-repo=*) OPT_SOURCE_REPO=${1#*=} ;;
            --harden) OPT_HARDEN=1 ;;
            --no-harden) OPT_HARDEN=0 ;;
            --yes | -y) ASSUME_YES=1 ;;
            -h | --help) node_usage; exit 0 ;;
            *) node_usage >&2; die "unknown option: $1" ;;
        esac
        shift
    done
}

# Reads data, never shell code; yappers-server reads it too.
node_load_state() {
    local key value
    [[ -r $NODE_STATE ]] || return 0
    while IFS='=' read -r key value; do
        case $key in
            DOMAIN) DOMAIN=$value ;;
            ALIASES) ALIASES=$value ;;
            EMAIL) EMAIL=$value ;;
            PUBLIC_IP) PUBLIC_IP=$value ;;
            WITH_MAILBOX) WITH_MAILBOX=$value ;;
            MAILBOX_BUDGET) MAILBOX_BUDGET=$value ;;
            BINARIES) BINARIES=$value ;;
            RELEASES_REPO) RELEASES_REPO=$value ;;
            SOURCE_REPO) SOURCE_REPO=$value ;;
            HARDEN) HARDEN=$value ;;
        esac
    done <"$NODE_STATE"
    # The pkarr server always runs on a node; yappers-server's link and logs read this.
    WITH_PKARR=1
}

node_save_state() {
    write_file "$NODE_STATE" 0644 root root <<EOF || true
# The options of the last deploy/selfhost/relay-node.sh run; a re-run starts from them.
DOMAIN=$DOMAIN
ALIASES=$ALIASES
EMAIL=$EMAIL
PUBLIC_IP=$PUBLIC_IP
WITH_MAILBOX=$WITH_MAILBOX
MAILBOX_BUDGET=$MAILBOX_BUDGET
BINARIES=$BINARIES
RELEASES_REPO=$RELEASES_REPO
SOURCE_REPO=$SOURCE_REPO
HARDEN=$HARDEN
EOF
}

node_merge_options() {
    local name
    node_load_state
    if [[ -n $OPT_DOMAIN ]]; then
        DOMAIN=${OPT_DOMAIN,,}
        DOMAIN=${DOMAIN%.}
    fi
    [[ -n $DOMAIN ]] || die "--domain is needed on the first run, such as us-1.relay.yappers.io"
    [[ -n $OPT_ALIASES ]] && ALIASES=$(printf '%s\n' ${OPT_ALIASES,,} | sort -u | xargs)
    [[ -n $OPT_EMAIL ]] && EMAIL=$OPT_EMAIL
    [[ -n $OPT_IP ]] && PUBLIC_IP=$OPT_IP
    [[ -n $OPT_MAILBOX ]] && WITH_MAILBOX=$OPT_MAILBOX
    [[ -n $OPT_BINARIES ]] && BINARIES=$OPT_BINARIES
    [[ -n $OPT_SOURCE_REPO ]] && SOURCE_REPO=$OPT_SOURCE_REPO
    [[ -n $OPT_HARDEN ]] && HARDEN=$OPT_HARDEN
    WITH_PKARR=1
    for name in "$DOMAIN" $ALIASES; do
        valid_node_name "$name" ||
            die "'$name' is no node name; project nodes are <region>-<n>.relay.yappers.io"
    done
    valid_binaries "$BINARIES" ||
        die "--binaries takes release, build, build:<git-ref>, build:<tarball> or dir:<folder>"
    [[ $BINARIES == build && $WITH_MAILBOX == 1 ]] &&
        die "hub-mailbox comes from the Yappers source: use --binaries build:<git-ref> or build:<source.tar.gz>"
    if [[ -n $OPT_BUDGET ]]; then
        MAILBOX_BUDGET=$(parse_size "$OPT_BUDGET") ||
            die "--mailbox-budget '$OPT_BUDGET' is no size such as 16G"
        ((MAILBOX_BUDGET >= 1 && MAILBOX_BUDGET <= MAX_MAILBOX_BUDGET)) ||
            die "--mailbox-budget must be at most 64G"
    fi
    if [[ -n $PUBLIC_IP ]]; then
        valid_ipv4 "$PUBLIC_IP" && ! private_ipv4 "$PUBLIC_IP" ||
            die "--ip '$PUBLIC_IP' is no public IPv4 address"
    fi
    if [[ -n $EMAIL ]]; then
        valid_email "$EMAIL" || die "--email '$EMAIL' is no e-mail address"
    fi
}

# -- Binaries ---------------------------------------------------------------------------------

release_binaries() {
    local name binary
    RELEASE_TAG=$(release_tag)
    say "Fetching Yappers $RELEASE_TAG for $ARCH"
    fetch "https://github.com/$RELEASES_REPO/releases/download/$RELEASE_TAG/SHA256SUMS" \
        "$WORK_DIR/SHA256SUMS"
    for name in iroh-relay iroh-dns-server hub-mailbox; do
        [[ $name == hub-mailbox && $WITH_MAILBOX != 1 ]] && continue
        binary=$(release_file "$RELEASE_TAG" "$name-linux-$ARCH")
        install -m 0755 "$binary" "$STAGE_DIR/$name"
    done
    if [[ $WITH_MAILBOX == 1 ]]; then
        POLICY_EXAMPLE=$(release_file "$RELEASE_TAG" hub-mailbox.example.toml)
    fi
}

# Ready binaries from a folder, such as the ones another node of the same OS runs.
dir_binaries() {
    local dir=${BINARIES#dir:} name
    for name in iroh-relay iroh-dns-server hub-mailbox; do
        [[ $name == hub-mailbox && $WITH_MAILBOX != 1 ]] && continue
        [[ -x $dir/$name ]] || die "$dir/$name is missing or not executable"
        install -m 0755 "$dir/$name" "$STAGE_DIR/$name"
    done
    if [[ $WITH_MAILBOX == 1 ]]; then
        POLICY_EXAMPLE=$dir/hub-mailbox.example.toml
        [[ -r $POLICY_EXAMPLE ]] || die "$POLICY_EXAMPLE is missing"
    fi
}

# rustup into /root/.rustup and /root/.cargo, with TOOLCHAIN.
ensure_rust() {
    export RUSTUP_HOME=/root/.rustup CARGO_HOME=/root/.cargo PATH="/root/.cargo/bin:$PATH"
    if ! command -v rustup >/dev/null 2>&1; then
        say "Installing rustup into /root/.cargo"
        fetch https://sh.rustup.rs "$WORK_DIR/rustup-init.sh"
        sh "$WORK_DIR/rustup-init.sh" -y --profile minimal --default-toolchain none --no-modify-path
    fi
    rustup toolchain install "$1" --profile minimal
}

# Unpacks the tarball or checks out the git ref SPEC; prints the source root.
fetch_source() {
    local spec=$1 dir lock
    if [[ -f $spec ]]; then
        dir=$BUILD_ROOT/src
        mkdir -p "$dir"
        # The previous unpack goes (a copy of source, no data); target/ stays for speed.
        find "$dir" -mindepth 1 -maxdepth 1 ! -name target -exec rm -rf {} +
        tar -xzf "$spec" -C "$dir" || die "$spec holds no Yappers source tree (not a .tar.gz)"
        if [[ ! -f $dir/Cargo.lock ]]; then
            # An empty result must not fall back to the current directory.
            lock=$(find "$dir" -mindepth 2 -maxdepth 2 -name Cargo.lock | head -n 1)
            [[ -n $lock ]] || die "$spec holds no Yappers source tree (no Cargo.lock)"
            dir=$(dirname "$lock")
        fi
    else
        dir=$BUILD_ROOT/repo
        [[ -d $dir/.git ]] || git clone --quiet --no-checkout "$SOURCE_REPO" "$dir"
        git -C "$dir" fetch --quiet --force --tags origin '+refs/heads/*:refs/remotes/origin/*'
        git -C "$dir" checkout --quiet --force --detach \
            "$(git -C "$dir" rev-parse --verify --quiet "origin/$spec^{commit}" ||
                git -C "$dir" rev-parse --verify "$spec^{commit}")"
    fi
    [[ -f $dir/Cargo.lock && -f $dir/apps/hub-mailbox/Cargo.toml ]] ||
        die "$spec holds no Yappers source tree (Cargo.lock, apps/hub-mailbox)"
    printf '%s\n' "$dir"
}

# Builds the binaries the way the release workflow does: hub-mailbox from the source with
# --locked, the relay and pkarr server with cargo install --locked at IROH_SERVERS_VERSION.
build_binaries() {
    local spec="" src="" toolchain=$RUST_TOOLCHAIN_FALLBACK locked root name
    # Plain `build`: the relay and pkarr server from crates.io, no Yappers source.
    [[ $BINARIES == build:* ]] && spec=${BINARIES#build:}
    if [[ -n $spec ]]; then
        src=$(fetch_source "$spec")
        locked=$(lock_version "$src/Cargo.lock" iroh-relay)
        [[ $locked == "$IROH_SERVERS_VERSION" ]] ||
            die "the source pins iroh-relay $locked, not $IROH_SERVERS_VERSION; update IROH_SERVERS_VERSION in relay-node.sh"
        toolchain=$(source_toolchain "$src")
    fi
    ensure_rust "$toolchain"
    export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-$(build_jobs "$(memory_kib)")}
    root=$BUILD_ROOT/iroh-servers-$IROH_SERVERS_VERSION
    say "Building iroh-relay and iroh-dns-server $IROH_SERVERS_VERSION (rust $toolchain, $CARGO_BUILD_JOBS jobs)"
    [[ -x $root/bin/iroh-relay ]] || cargo "+$toolchain" install --locked --root "$root" \
        --version "=$IROH_SERVERS_VERSION" iroh-relay --features server
    [[ -x $root/bin/iroh-dns-server ]] || cargo "+$toolchain" install --locked --root "$root" \
        --version "=$IROH_SERVERS_VERSION" iroh-dns-server
    install -m 0755 "$root/bin/iroh-relay" "$root/bin/iroh-dns-server" "$STAGE_DIR/"
    if [[ $WITH_MAILBOX == 1 ]]; then
        say "Building hub-mailbox from $spec"
        (cd "$src" && CARGO_TARGET_DIR=$BUILD_ROOT/target cargo build --release --locked -p hub-mailbox)
        install -m 0755 "$BUILD_ROOT/target/release/hub-mailbox" "$STAGE_DIR/"
        POLICY_EXAMPLE=$src/deploy/hub-mailbox/config.example.toml
    fi
    for name in "$STAGE_DIR"/*; do
        strip "$name" 2>/dev/null || true
    done
}

# Installs the staged binary NAME for UNIT; the one it replaces stays as NAME.prev-STAMP.
install_binary() {
    local name=$1 unit=$2 target=$BIN_DIR/$1 built
    built=$(elf_arch "$STAGE_DIR/$name")
    [[ $built == "$ARCH" ]] ||
        die "$name is built for $built, but this host is $ARCH; use binaries for $ARCH (or --binaries build)"
    "$STAGE_DIR/$name" --help >/dev/null || die "the new $name does not run on this host"
    if [[ -x $target ]] && cmp -s "$STAGE_DIR/$name" "$target"; then
        return 0
    fi
    [[ -e $target ]] && cp -a -- "$target" "$target.prev-$STAMP"
    install -m 0755 -o root -g root "$STAGE_DIR/$name" "$target.new"
    mv -f -- "$target.new" "$target"
    note "installed $target${RELEASE_TAG:+ ($RELEASE_TAG)}"
    CHANGED_UNITS+=("$unit")
}

# -- System -----------------------------------------------------------------------------------

# A swap file of GIB GiB at SWAP_FILE, on now and at boot, so a build has room.
add_build_swap() {
    local gib=$1
    ((gib > 0)) || return 0
    [[ -e $SWAP_FILE ]] && { swapon "$SWAP_FILE" 2>/dev/null || true; return 0; }
    say "Adding a ${gib}G swap file for the build ($SWAP_FILE)"
    fallocate -l "${gib}G" "$SWAP_FILE" 2>/dev/null ||
        dd if=/dev/zero of="$SWAP_FILE" bs=1M count=$((gib * 1024)) status=none
    chmod 600 "$SWAP_FILE"
    mkswap "$SWAP_FILE" >/dev/null
    swapon "$SWAP_FILE"
    grep -qs "^$SWAP_FILE " /etc/fstab || printf '%s none swap sw 0 0\n' "$SWAP_FILE" >>/etc/fstab
}

# -- Hardening (--harden) -----------------------------------------------------------------------

# The port sshd listens on, 22 when sshd does not say.
ssh_port() {
    local port
    port=$({ sshd -T 2>/dev/null || true; } | awk '$1 == "port" { print $2; exit }')
    printf '%s\n' "${port:-22}"
}

# SSH by key only, when root has a key; checked with `sshd -t` before sshd reloads.
harden_ssh() {
    if ! root_has_ssh_key; then
        warn "--harden: root has no SSH key in /root/.ssh/authorized_keys, so password login stays"
        return 0
    fi
    harden_sshd_config | write_file "$SSHD_DROPIN" 0644 root root || return 0
    if ! sshd -t; then
        rm -f -- "$SSHD_DROPIN"
        die "--harden: sshd refused the key-only settings; nothing was changed"
    fi
    systemctl reload ssh 2>/dev/null || systemctl reload sshd
    note "SSH: keys only ($SSHD_DROPIN)"
}

# The default-drop base firewall, checked with `nft -c` first; skipped under ufw/firewalld.
harden_firewall() {
    local port
    if command -v ufw >/dev/null && ufw status 2>/dev/null | grep -q '^Status: active'; then
        warn "--harden: ufw is active, so it keeps the base firewall"
        return 0
    fi
    if command -v firewall-cmd >/dev/null && firewall-cmd --state >/dev/null 2>&1; then
        warn "--harden: firewalld is active, so it keeps the base firewall"
        return 0
    fi
    port=$(ssh_port)
    base_firewall_rules "$port" "$WITH_MAILBOX" >"$WORK_DIR/base.nft"
    nft -c -f "$WORK_DIR/base.nft" || die "--harden: nftables refused the base rules; nothing was loaded"
    write_file "$BASE_FIREWALL" 0644 root root <"$WORK_DIR/base.nft" || return 0
    systemctl enable nftables.service >/dev/null 2>&1
    systemctl restart nftables.service
    # The node's own table is PartOf nftables.service; load it again either way.
    systemctl restart "$FIREWALL_UNIT"
    note "firewall: input dropped by default but SSH ($port/tcp) and the node's ports ($BASE_FIREWALL)"
}

harden_host() {
    harden_ssh
    harden_firewall
    note "To undo: rm $SSHD_DROPIN && systemctl reload ssh; restore $BASE_FIREWALL.bak-$STAMP"
    note "(or delete it) && systemctl restart nftables. Check a new SSH login before closing this one."
}

# nginx without its default site starting on port 80, which belongs to the relay.
install_nginx() {
    command -v nginx >/dev/null 2>&1 && return 0
    printf '#!/bin/sh\nexit 101\n' >/usr/sbin/policy-rc.d
    chmod +x /usr/sbin/policy-rc.d
    install_packages nginx || { rm -f /usr/sbin/policy-rc.d; die "nginx did not install"; }
    rm -f /usr/sbin/policy-rc.d
}

node_accounts() {
    ensure_user "$RELAY_USER" "${RELAY_CONF%/*}"
    ensure_user "$PKARR_USER" "$PKARR_DATA"
    install -d -m 0755 -o root -g root "$CONF_DIR" "$LIB_DIR" "${RELAY_CONF%/*}" "${PKARR_CONF%/*}"
    install -d -m 0750 -o "$RELAY_USER" -g "$RELAY_USER" "$RELAY_CERTS"
    install -d -m 0700 -o "$PKARR_USER" -g "$PKARR_USER" "$PKARR_DATA"
    install -d -m 0755 "$HOOKS/pre" "$HOOKS/post" "$HOOKS/deploy"
    if [[ $WITH_MAILBOX == 1 ]]; then
        ensure_user "$MAILBOX_USER" "$MAILBOX_DATA"
        install -d -m 0755 -o root -g root "${MAILBOX_POLICY%/*}"
        install -d -m 0700 -o "$MAILBOX_USER" -g "$MAILBOX_USER" "$MAILBOX_DATA"
    fi
}

# Copies this folder's helpers and the CLI to where yappers-server finds them.
install_node_cli() {
    local name
    # No .bak copies of these: the folder they come from is the source.
    for name in install.sh relay-node.sh time-sync.sh uninstall.sh; do
        BACKUP_STAMP="" write_file "$LIB_DIR/$name" 0755 root root <"$NODE_HERE/$name" || true
    done
    BACKUP_STAMP="" write_file "$SERVER_CLI" 0755 root root <"$NODE_HERE/yappers-server" || true
}

write_node_configs() {
    local names="$DOMAIN${ALIASES:+ $ALIASES}" version
    node_relay_config "$DOMAIN" | write_file "$RELAY_CONF" 0640 root "$RELAY_USER" &&
        CHANGED_UNITS+=("$RELAY_UNIT")
    write_unit "$RELAY_UNIT" < <(node_relay_unit)
    node_pkarr_config "$DOMAIN" "$NODE_IPV4" | write_file "$PKARR_CONF" 0640 root "$PKARR_USER" &&
        CHANGED_UNITS+=("$PKARR_UNIT")
    write_unit "$PKARR_UNIT" < <(node_pkarr_unit)
    version=$(nginx -v 2>&1 | sed -n 's|.*nginx/\([0-9.]*\).*|\1|p')
    node_nginx_limits | write_file "$NGINX_LIMITS" 0644 root root || true
    node_nginx_site "$DOMAIN" "$names" "${version:-0}" | write_file "$NGINX_SITE" 0644 root root || true
    ln -sfn "$NGINX_SITE" "$NGINX_ENABLED/yappers-pkarr"
    rm -f "$NGINX_ENABLED/default"
    # certbot runs every executable file in its hook folders, so hooks get no .bak copies.
    node_hook pre "$DOMAIN" | BACKUP_STAMP="" write_file "$HOOKS/pre/iroh-relay.sh" 0755 root root || true
    node_hook post "$DOMAIN" | BACKUP_STAMP="" write_file "$HOOKS/post/iroh-relay.sh" 0755 root root || true
    node_hook deploy-relay "$DOMAIN" |
        BACKUP_STAMP="" write_file "$HOOKS/deploy/iroh-relay.sh" 0755 root root || true
    node_hook deploy-nginx "$DOMAIN" |
        BACKUP_STAMP="" write_file "$HOOKS/deploy/nginx.sh" 0755 root root || true
    if [[ $WITH_MAILBOX == 1 ]]; then
        write_node_mailbox
    elif [[ -f $UNIT_DIR/$MAILBOX_UNIT ]]; then
        say "Stopping the mailbox (its data in $MAILBOX_DATA stays)"
        systemctl disable --now "$MAILBOX_UNIT" >/dev/null 2>&1 || true
    fi
}

write_node_mailbox() {
    local policy=""
    # A new policy takes the example with this node's budgets; an existing one keeps the
    # operator's edits, and its budgets change only with --mailbox-budget.
    if [[ ! -f $MAILBOX_POLICY ]]; then
        policy=$(budget_policy "$POLICY_EXAMPLE" "$MAILBOX_BUDGET") ||
            die "the mailbox policy example lacks a budget line"
    elif [[ -n $OPT_BUDGET ]]; then
        policy=$(budget_policy "$MAILBOX_POLICY" "$MAILBOX_BUDGET") ||
            die "$MAILBOX_POLICY lacks a budget line; restore it from the example"
    fi
    if [[ -n $policy ]] &&
        printf '%s\n' "$policy" | write_file "$MAILBOX_POLICY" 0640 root "$MAILBOX_USER"; then
        CHANGED_UNITS+=("$MAILBOX_UNIT")
    fi
    write_unit "$MAILBOX_UNIT" < <(node_mailbox_unit)
    node_mailbox_dropin "$DOMAIN" | write_file "$MAILBOX_DROPIN" 0644 root root &&
        CHANGED_UNITS+=("$MAILBOX_UNIT")
    return 0
}

# Whether the certificate at PATH names every one of NAMES.
cert_covers() {
    local path=$1 names name
    shift
    names=$(openssl x509 -noout -ext subjectAltName -in "$path" 2>/dev/null |
        tr ',' '\n' | sed 's/^ *//') || return 1
    for name in "$@"; do
        grep -qxF "DNS:$name" <<<"$names" || return 1
    done
}

# The certificate for DOMAIN and the aliases, from certbot standalone on port 80 (the relay's:
# certbot stops and starts it around every renewal), copied by the deploy hooks.
node_certificate() {
    local names=("$DOMAIN") args=() account=(--register-unsafely-without-email) name
    # shellcheck disable=SC2206 # one name per word
    names+=($ALIASES)
    if ! cert_covers "$LIVE/$DOMAIN/cert.pem" "${names[@]}"; then
        for name in "${names[@]}"; do args+=(-d "$name"); done
        [[ -n $EMAIL ]] && account=(--email "$EMAIL")
        say "Getting a Let's Encrypt certificate for ${names[*]}"
        systemctl stop "$RELAY_UNIT" 2>/dev/null || true
        certbot certonly --standalone --non-interactive --agree-tos "${account[@]}" \
            --key-type ecdsa --cert-name "$DOMAIN" "${args[@]}" --expand \
            --pre-hook "systemctl stop $RELAY_UNIT" --post-hook "systemctl start $RELAY_UNIT" ||
            die "Let's Encrypt gave no certificate. Check that ${names[*]} point here and that TCP
       port 80 is reachable from the internet (provider firewalls included)."
        # The relay reads its certificate at start.
        CHANGED_UNITS+=("$RELAY_UNIT")
    fi
    sh "$HOOKS/deploy/iroh-relay.sh"
}

start_pkarr_node() {
    start_unit "$PKARR_UNIT"
    if ! wait_for 60 curl -fsS --max-time 5 "http://127.0.0.1:$PKARR_HTTP_PORT/healthcheck"; then
        journalctl -u "$PKARR_UNIT" -n 30 --no-pager >&2 || true
        die "iroh-dns-server does not answer on 127.0.0.1:$PKARR_HTTP_PORT"
    fi
    nginx -t 2>&1 | sed 's/^/    /'
    systemctl enable "$NGINX_UNIT" >/dev/null 2>&1
    systemctl reload-or-restart "$NGINX_UNIT"
}

# Starts the mailbox; a new binary that refuses the store (no migrations before v1) is
# swapped back for the one before, and the store is never touched.
start_mailbox_node() {
    local previous=$BIN_DIR/hub-mailbox.prev-$STAMP
    start_unit "$MAILBOX_UNIT"
    wait_for 120 mailbox_ready && return 0
    if journalctl -u "$MAILBOX_UNIT" -n 50 --no-pager 2>/dev/null |
        grep -q 'unsupported mailbox schema' && [[ -x $previous ]]; then
        install -m 0755 "$previous" "$BIN_DIR/hub-mailbox"
        systemctl restart "$MAILBOX_UNIT" || true
        die "the new hub-mailbox cannot open this store (no store migrations before v1); the
       previous binary runs again. To upgrade anyway, give up the queued messages:
         systemctl stop $MAILBOX_UNIT; mv $MAILBOX_DATA/mailbox.redb $MAILBOX_DATA/mailbox.redb.old
       keep endpoint.key and service.mode, and run relay-node.sh again."
    fi
    journalctl -u "$MAILBOX_UNIT" -n 30 --no-pager >&2 || true
    die "the mailbox is not ready (http://$MAILBOX_HEALTH/health/ready)"
}

# -- Health -----------------------------------------------------------------------------------

pkarr_through_nginx() {
    curl -s -o /dev/null -w '%{http_code}' --max-time 5 --resolve "$DOMAIN:$PKARR_PORT:127.0.0.1" \
        "https://$DOMAIN:$PKARR_PORT/pkarr/$PKARR_PROBE_KEY" || true
}

port_listens() {
    [[ -n $(port_owners "$1" "$2") ]]
}

# Prints one line per check and returns the number that failed. yappers-server status runs it.
node_health() {
    local failed=0 code spec metrics
    check() {
        local label=$1
        shift
        if "$@" >/dev/null 2>&1; then
            printf '  ok    %s\n' "$label"
        else
            printf '  FAIL  %s\n' "$label"
            failed=$((failed + 1))
        fi
    }
    check "relay https://$DOMAIN/healthz" relay_healthy
    check "relay http://$DOMAIN/generate_204" relay_captive_portal
    code=$(pkarr_through_nginx)
    check "pkarr GET through nginx on $PKARR_PORT (HTTP $code)" test "$code" = 404 -o "$code" = 200
    check "iroh-dns-server on 127.0.0.1:$PKARR_HTTP_PORT" \
        curl -fsS --max-time 5 "http://127.0.0.1:$PKARR_HTTP_PORT/healthcheck"
    for spec in tcp:80 tcp:443 "tcp:$PKARR_PORT" "udp:$QUIC_PORT"; do
        check "listening on ${spec#*:}/${spec%%:*}" port_listens "${spec%%:*}" "${spec#*:}"
    done
    check "clock NTP-synchronized (timedatectl)" \
        test "$(timedatectl show --property=NTPSynchronized --value 2>/dev/null)" = yes
    check "certificate valid for 14 more days" \
        openssl x509 -checkend 1209600 -noout -in "$LIVE/$DOMAIN/cert.pem"
    if [[ $WITH_MAILBOX == 1 ]]; then
        check "listening on $MAILBOX_PORT/udp" port_listens udp "$MAILBOX_PORT"
        check "mailbox http://$MAILBOX_HEALTH/health/ready" mailbox_ready
        metrics=$(curl -fsS --max-time 5 "http://$MAILBOX_HEALTH/metrics" 2>/dev/null || true)
        check "mailbox metrics" grep -q '^hub_mailbox_store_budget_bytes ' <<<"$metrics"
    fi
    unset -f check
    return "$failed"
}

node_summary() {
    local route="" from=${RELEASE_TAG:-$BINARIES}
    printf '\n'
    say "Relay node $DOMAIN is set up (binaries: $from)."
    note "Relay URL (BUNDLED_RELAY_URLS):        https://$DOMAIN"
    note "pkarr URL (BUNDLED_PKARR_RELAY_URLS):  https://$DOMAIN:$PKARR_PORT/pkarr"
    if [[ $WITH_MAILBOX == 1 && -r $MAILBOX_DATA/mailbox-client.json ]]; then
        route=$(tr -d ' \t\r\n' <"$MAILBOX_DATA/mailbox-client.json")
        note "Mailbox route (operator-mailbox.json): $route"
        note "Back up $MAILBOX_DATA/endpoint.key: it is the mailbox's identity."
    fi
    note "Changed files were kept as <file>.bak-$STAMP, replaced binaries as <binary>.prev-$STAMP."
    note "Check from another machine: curl -I https://$DOMAIN/ and UDP $QUIC_PORT in the provider firewall."
}

node_main() {
    local packages failed=0
    trap 'on_error $LINENO' ERR
    trap cleanup EXIT
    node_parse_args "$@"
    require_root
    check_os
    node_merge_options
    STAMP=$(date -u +%Y%m%dT%H%M%SZ)
    BACKUP_STAMP=$STAMP
    WORK_DIR=$(mktemp -d "$WORK_PARENT/.yappers-node.XXXXXX")
    STAGE_DIR=$WORK_DIR/bin
    mkdir -p "$STAGE_DIR"
    install_packages ca-certificates curl iproute2 bind9-dnsutils
    say "Checking that ${DOMAIN}${ALIASES:+ $ALIASES} point at this server"
    local name
    for name in "$DOMAIN" $ALIASES; do
        DOMAIN=$name check_dns
    done
    NODE_IPV4=$(dig +short A "$DOMAIN" | grep -E '^[0-9.]+$' | head -n 1 || true)
    NODE_IPV4=${NODE_IPV4:-${PUBLIC_IP:-$(route_ipv4)}}
    mapfile -t specs < <(node_port_specs)
    check_ports "${specs[@]}"
    [[ $WITH_MAILBOX == 1 ]] && check_disk
    local swap_gib=0
    if [[ $BINARIES == build* ]]; then
        swap_gib=$(swap_to_add_gib "$(memory_kib)" "$(df -B1 --output=avail / | tail -n 1 | tr -d ' ')")
        ((swap_gib > 0 || $(memory_kib) >= BUILD_MEMORY_KIB)) ||
            warn "too little memory and disk for a build swap file; the build may run out of memory"
    fi

    say "About to set up the relay node $DOMAIN ($ARCH, binaries: $BINARIES):"
    note "relay (iroh-relay $IROH_SERVERS_VERSION): TCP 80, 443 and UDP $QUIC_PORT"
    note "pkarr (iroh-dns-server) behind nginx: TCP $PKARR_PORT"
    [[ $WITH_MAILBOX == 1 ]] &&
        note "mailbox (hub-mailbox): UDP $MAILBOX_PORT, budget $(format_size "$MAILBOX_BUDGET")"
    if [[ $BINARIES == build* ]]; then
        note "build: $(build_jobs "$(memory_kib)") cargo jobs$( ((swap_gib > 0)) && printf ', a %sG swap file %s' "$swap_gib" "$SWAP_FILE")"
    fi
    [[ $HARDEN == 1 ]] &&
        note "--harden: SSH by key only (if root has a key), default-drop firewall with SSH and the node"
    note "TLS: certbot standalone (stops the relay for a few seconds at renewal)"
    note "Time: four public NTP sources, a forced resync every ten minutes."
    note "Using Let's Encrypt means accepting its Subscriber Agreement."
    confirm "Go ahead?" || die "nothing was changed${INSTALLED[*]:+ but installing ${INSTALLED[*]}}"

    packages=(tar nftables qrencode certbot openssl)
    command -v chronyc >/dev/null 2>&1 || packages+=(systemd-timesyncd)
    [[ $BINARIES == build* ]] && packages+=(build-essential pkg-config git binutils)
    install_packages "${packages[@]}"
    install_nginx
    node_accounts
    [[ $BINARIES == build* ]] && add_build_swap "$swap_gib"
    case $BINARIES in
        release) release_binaries ;;
        dir:*) dir_binaries ;;
        *) build_binaries ;;
    esac
    install_binary iroh-relay "$RELAY_UNIT"
    install_binary iroh-dns-server "$PKARR_UNIT"
    [[ $WITH_MAILBOX == 1 ]] && install_binary hub-mailbox "$MAILBOX_UNIT"
    install_node_cli
    bash "$LIB_DIR/time-sync.sh" install ||
        warn "time sync is not set up; the mailbox answers no time until the clock is synced"
    node_save_state
    write_node_configs
    open_ports
    [[ $HARDEN == 1 ]] && harden_host
    systemctl daemon-reload
    node_certificate
    start_relay
    start_pkarr_node
    [[ $WITH_MAILBOX == 1 ]] && start_mailbox_node

    say "Health check"
    node_health || failed=$?
    node_summary
    ((failed == 0)) || die "$failed health check(s) failed; see above"
}

if [[ ${YAPPERS_NODE_LIBRARY:-0} != 1 ]]; then
    node_main "$@"
fi
