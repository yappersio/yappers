#!/usr/bin/env bash
# Install beside the mailbox; original provider credentials remain root-only.
set -Eeuo pipefail
umask 077

usage() {
    cat <<'EOF'
Usage: install.sh --binary PATH --config PATH --hpke-key PATH [providers]
  --apns-key PATH       Root-only APNs .p8 file, when [apns] is configured.
  --fcm-account PATH    Root-only FCM service-account JSON, when [fcm] is configured.

Start with config.example.toml; fill its public identifiers, not private keys.
Provision credentials outside the repository, owned by root with mode 0600 or 0400.
The service reads private systemd credential copies. No credentials are printed.
EOF
}

credential_line() {
    local name=$1 path mode
    path=$(realpath -e -- "$2")
    mode=$(stat -Lc '%u:%a' -- "$path")
    [[ $mode == 0:600 || $mode == 0:400 ]] || {
        printf 'Credential must be root-owned and mode 0600 or 0400: %s\n' "$path" >&2
        return 1
    }
    # systemd reads LoadCredential= unquoted (a quoted one fails at start with "Protocol
    # error"), so refuse any path it would split, unquote or expand.
    [[ $path =~ ^[A-Za-z0-9._/@+-]+$ ]] || {
        printf 'Credential path must use only letters, digits and ._/@+-: %s\n' "$path" >&2
        return 1
    }
    printf 'LoadCredential=%s:%s\n' "$name" "$path"
}

main() {
    local binary='' config='' hpke='' apns='' fcm='' here credentials
    while (($#)); do
        case $1 in
            --binary|--config|--hpke-key|--apns-key|--fcm-account)
                (($# >= 2)) || { usage >&2; return 2; }
                case $1 in
                    --binary) binary=$2 ;; --config) config=$2 ;;
                    --hpke-key) hpke=$2 ;; --apns-key) apns=$2 ;; --fcm-account) fcm=$2 ;;
                esac
                shift 2 ;;
            -h|--help) usage; return ;;
            *) usage >&2; return 2 ;;
        esac
    done
    [[ $EUID == 0 && -x $binary && -f $config && -n $hpke && ( -n $apns || -n $fcm ) ]] || {
        usage >&2; return 2
    }
    # Validate every secret before changing files or starting a service.
    credentials=$(credential_line hpke.key "$hpke") || return
    if [[ -n $apns ]]; then credentials+=$'\n'$(credential_line apns.p8 "$apns") || return; fi
    if [[ -n $fcm ]]; then credentials+=$'\n'$(credential_line fcm.json "$fcm") || return; fi
    here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
    getent group hub-push >/dev/null || groupadd --system hub-push
    id hub-push >/dev/null 2>&1 || useradd --system --gid hub-push --no-create-home --shell /usr/sbin/nologin hub-push
    install -d -m 0755 /etc/hub-push-gateway /etc/systemd/system/hub-push-gateway.service.d
    if ! cmp -s -- "$binary" /usr/local/bin/hub-push-gateway; then
        install -m 0755 -- "$binary" /usr/local/bin/hub-push-gateway
    fi
    if ! cmp -s -- "$config" /etc/hub-push-gateway/config.toml; then
        install -m 0644 -- "$config" /etc/hub-push-gateway/config.toml
    fi
    install -m 0644 -- "$here/hub-push-gateway.service" /etc/systemd/system/hub-push-gateway.service
    printf '[Service]\n%s\n' "$credentials" > /etc/systemd/system/hub-push-gateway.service.d/credentials.conf
    chmod 0600 /etc/systemd/system/hub-push-gateway.service.d/credentials.conf
    systemctl daemon-reload
    systemctl enable hub-push-gateway.service
    systemctl restart hub-push-gateway.service
    systemctl is-active --quiet hub-push-gateway.service
    printf 'Gateway started. Co-located mailbox override: HUB_MAILBOX_PUSH_GATEWAY=http://127.0.0.1:8450\n'
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then main "$@"; fi
