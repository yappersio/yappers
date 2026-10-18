#!/usr/bin/env bash
# Stops and removes what deploy/selfhost/install.sh set up. The data stays (the mailbox's
# endpoint.key and store, the pkarr records, the certificates, the configuration) unless
# --purge is given and confirmed by typing the server's name.
#
#   sudo bash uninstall.sh            # stop and disable; keep everything to come back to
#   sudo bash uninstall.sh --purge    # also delete the data, binaries, users and certificate

set -Eeuo pipefail

CONF_DIR=/etc/yappers
STATE_FILE="$CONF_DIR/selfhost.conf"
OPT_DIR=/opt/yappers
LIB_DIR=/usr/local/lib/yappers-selfhost
SERVER_CLI=/usr/local/bin/yappers-server
UNIT_DIR=/etc/systemd/system
CERTBOT_NAME=yappers-selfhost
UNITS=(yappers-time-sync.timer yappers-time-sync.service yappers-mailbox.service yappers-pkarr.service yappers-relay.service
    yappers-firewall.service)
DATA_DIRS=(/var/lib/yappers-relay /var/lib/yappers-mailbox /var/lib/yappers-pkarr)
USERS=(yappers-relay yappers-mailbox yappers-pkarr)
PORTS=(80/tcp 443/tcp 7842/udp 7843/udp 8443/tcp)

PURGE=0
ASSUME_YES=0

usage() {
    cat <<'EOF'
Usage: uninstall.sh [--purge] [--yes]

  --purge   Also delete the mailbox's identity and store, the pkarr records, the certificate,
            the configuration, the binaries and the service users. Asks you to type the
            server's name first; --yes does not skip that.
  --yes     Do not ask before stopping the services.
EOF
}

say() { printf '==> %s\n' "$*"; }
die() {
    printf 'ERROR: %s\n' "$*" >&2
    exit 1
}

ask() {
    local answer
    if ! { : </dev/tty; } 2>/dev/null; then
        die "no terminal to ask on"
    fi
    printf '%s ' "$1" >/dev/tty
    read -r answer </dev/tty || answer=""
    printf '%s\n' "$answer"
}

main() {
    local domain="" unit rule answer user
    while (($#)); do
        case $1 in
            --purge) PURGE=1 ;;
            --yes | -y) ASSUME_YES=1 ;;
            -h | --help) usage; exit 0 ;;
            *) usage >&2; die "unknown option: $1" ;;
        esac
        shift
    done
    ((EUID == 0)) || die "run it as root"
    [[ -r $STATE_FILE ]] && domain=$(sed -n 's/^DOMAIN=//p' "$STATE_FILE")

    if ((PURGE)); then
        [[ -n $domain ]] || domain=delete
        printf 'This deletes the mailbox identity (endpoint.key) and every queued message, the\n'
        printf 'pkarr records and the certificate of %s. It cannot be undone.\n' "$domain"
        answer=$(ask "Type '$domain' to delete everything:")
        [[ $answer == "$domain" ]] || die "nothing was deleted"
    elif ((!ASSUME_YES)); then
        answer=$(ask "Stop and remove the Yappers services on ${domain:-this server}? [y/N]")
        [[ $answer == y || $answer == Y || $answer == yes ]] || die "nothing was changed"
    fi

    say "Stopping the services"
    for unit in "${UNITS[@]}"; do
        systemctl disable --now "$unit" >/dev/null 2>&1 || true
        rm -f -- "$UNIT_DIR/$unit"
        rm -rf -- "$UNIT_DIR/$unit.d"
    done
    systemctl daemon-reload
    nft delete table inet yappers >/dev/null 2>&1 || true
    if command -v ufw >/dev/null && ufw status 2>/dev/null | grep -q '^Status: active'; then
        for rule in "${PORTS[@]}"; do
            ufw delete allow "$rule" >/dev/null 2>&1 || true
        done
    fi
    if command -v firewall-cmd >/dev/null && firewall-cmd --state >/dev/null 2>&1; then
        for rule in "${PORTS[@]}"; do
            firewall-cmd --permanent --remove-port="$rule" >/dev/null 2>&1 || true
        done
        firewall-cmd --reload >/dev/null 2>&1 || true
    fi

    if ((!PURGE)); then
        say "Stopped. Kept: ${DATA_DIRS[*]}, $CONF_DIR, $OPT_DIR and the certificate."
        printf '    Run install.sh again to start them; uninstall.sh --purge deletes them.\n'
        if [[ -e /etc/letsencrypt/renewal/$CERTBOT_NAME.conf ]]; then
            printf '    certbot still renews the certificate %s.\n' "$CERTBOT_NAME"
        fi
        return 0
    fi

    say "Deleting the data, configuration, binaries and service users"
    if command -v certbot >/dev/null && [[ -e /etc/letsencrypt/renewal/$CERTBOT_NAME.conf ]]; then
        certbot delete --non-interactive --cert-name "$CERTBOT_NAME" >/dev/null 2>&1 || true
    fi
    rm -rf -- "${DATA_DIRS[@]}" "$CONF_DIR" "$OPT_DIR" "$LIB_DIR"
    rm -f -- "$SERVER_CLI"
    for user in "${USERS[@]}"; do
        if id -u "$user" >/dev/null 2>&1; then
            userdel "$user" >/dev/null 2>&1 || true
        fi
    done
    say "Removed."
}

main "$@"
