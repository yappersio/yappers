#!/usr/bin/env bash
# Standalone coordinator entry: sudo bash time-sync.sh install. Never changes Yappers signed data.
set -Eeuo pipefail
TIME_LIB=/usr/local/lib/yappers-selfhost
TIME_ETC=/etc/yappers
TIME_UNIT_DIR=/etc/systemd/system
TIME_BACKEND_FILE="$TIME_ETC/time-sync-backend"
TIME_SCRIPT="$TIME_LIB/time-sync.sh"
TIME_SERVERS='time.cloudflare.com time.google.com time.windows.com pool.ntp.org'
time_note() { printf 'yappers-time: %s\n' "$*"; }
time_warn() { printf 'yappers-time WARNING: %s\n' "$*" >&2; }
time_timesyncd_config() {
    cat <<EOF
[Time]
NTP=$TIME_SERVERS
FallbackNTP=
RootDistanceMaxSec=5
PollIntervalMinSec=32
PollIntervalMaxSec=512
EOF
}
time_chrony_config() {
    local server
    for server in $TIME_SERVERS; do printf 'server %s iburst\n' "$server"; done
}
time_service_unit() {
    cat <<EOF
[Unit]
Description=Yappers periodic time resynchronization and source diagnostics
After=network-online.target
Wants=network-online.target
[Service]
Type=oneshot
ExecStart=$TIME_SCRIPT resync
TimeoutStartSec=90
StandardOutput=journal
StandardError=journal
SyslogIdentifier=yappers-time-sync
EOF
}
time_timer_unit() {
    cat <<'EOF'
[Unit]
Description=Resynchronize Yappers server time every ten minutes
[Timer]
OnBootSec=30s
OnUnitActiveSec=10min
AccuracySec=10s
Unit=yappers-time-sync.service
[Install]
WantedBy=timers.target
EOF
}
time_choose_backend() {
    if command -v chronyc >/dev/null 2>&1; then
        if systemctl cat chrony.service >/dev/null 2>&1; then printf 'chrony chrony.service\n'
        elif systemctl cat chronyd.service >/dev/null 2>&1; then printf 'chrony chronyd.service\n'
        else time_warn 'chronyc exists but no managed chrony unit was found'; return 1; fi
    else
        systemctl cat systemd-timesyncd.service >/dev/null 2>&1 || {
            time_warn 'install systemd-timesyncd or chrony before enabling server time'; return 1;
        }
        printf 'timesyncd systemd-timesyncd.service\n'
    fi
}
time_install() {
    [[ $EUID == 0 ]] || { time_warn 'run install as root'; return 1; }
    local backend unit source config
    read -r backend unit < <(time_choose_backend)
    [[ -n ${backend:-} && -n ${unit:-} ]] || return 1
    install -d -m 0755 "$TIME_LIB" "$TIME_ETC" "$TIME_UNIT_DIR"
    source=$(readlink -f -- "${BASH_SOURCE[0]}")
    [[ $source == "$TIME_SCRIPT" ]] || install -m 0755 -- "$source" "$TIME_SCRIPT"
    if [[ $backend == chrony ]]; then
        if [[ -f /etc/chrony/chrony.conf ]]; then config=/etc/chrony/chrony.conf
        elif [[ -f /etc/chrony.conf ]]; then config=/etc/chrony.conf
        else time_warn 'chrony configuration was not found'; return 1; fi
        install -d -m 0755 /etc/chrony/conf.d
        time_chrony_config >/etc/chrony/conf.d/80-yappers-time.conf
        if ! awk '$1=="confdir"{for(i=2;i<=NF;i++)if($i=="/etc/chrony/conf.d")found=1}END{exit !found}' "$config" &&
            ! grep -qxF 'include /etc/chrony/conf.d/80-yappers-time.conf' "$config"; then
            printf '\ninclude /etc/chrony/conf.d/80-yappers-time.conf\n' >>"$config"
        fi
        systemctl disable --now systemd-timesyncd.service >/dev/null 2>&1 || true
    else
        install -d -m 0755 /etc/systemd/timesyncd.conf.d
        time_timesyncd_config >/etc/systemd/timesyncd.conf.d/80-yappers.conf
    fi
    printf '%s %s\n' "$backend" "$unit" >"$TIME_BACKEND_FILE"
    time_service_unit >"$TIME_UNIT_DIR/yappers-time-sync.service"
    time_timer_unit >"$TIME_UNIT_DIR/yappers-time-sync.timer"
    systemctl daemon-reload
    time_activate_and_resync "$backend" "$unit"
}
# Config was written before this call. enable --now alone does not reload an active chrony.
time_activate_and_resync() {
    local backend=$1 unit=$2
    systemctl enable --now "$unit"
    if [[ $backend == chrony ]]; then
        systemctl restart "$unit" || { time_warn 'chrony restart failed; new sources were not activated'; return 1; }
    fi
    systemctl enable --now yappers-time-sync.timer
    time_note "enabled $backend with all four public sources and ten-minute resynchronization"
    time_resync || true
}
time_resync() {
    local backend unit status attempt source before_ref current_ref
    [[ -r $TIME_BACKEND_FILE ]] || { time_warn 'time backend is not configured'; return 1; }
    read -r backend unit <"$TIME_BACKEND_FILE"
    case "$backend $unit" in
        'chrony chrony.service'|'chrony chronyd.service')
            status=$(LC_ALL=C chronyc -n tracking 2>/dev/null || true)
            time_note 'before resync:'; printf '%s\n' "$status"
            before_ref=$(sed -n 's/^Ref time (UTC)[[:space:]]*:[[:space:]]*//p' <<<"$status")
            if ! chronyc makestep 0.1 1 || ! chronyc burst 2/4; then
                time_warn 'no NTP source available to start fresh chrony resynchronization'; return 1
            fi
            for attempt in {1..12}; do
                status=$(LC_ALL=C chronyc -n tracking 2>/dev/null || true)
                current_ref=$(sed -n 's/^Ref time (UTC)[[:space:]]*:[[:space:]]*//p' <<<"$status")
                if [[ -n $current_ref && $current_ref != "$before_ref" ]] && chronyc waitsync 1 0.5 0 1; then
                    time_note 'fresh chrony source and offset:'
                    chronyc -n sources; printf '%s\n' "$status"; return 0
                fi
                sleep 5
            done
            time_warn 'no NTP source answered a usable fresh chrony resynchronization'
            chronyc -n sources || true; return 1
            ;;
        'timesyncd systemd-timesyncd.service')
            time_note 'before resync:'; LC_ALL=C timedatectl timesync-status --no-pager || true
            if ! systemctl restart systemd-timesyncd.service; then
                time_warn 'no NTP source available: timesyncd restart failed'; return 1
            fi
            for attempt in {1..12}; do
                status=$(LC_ALL=C timedatectl timesync-status --no-pager 2>/dev/null || true)
                source=$(timedatectl show-timesync --property=ServerName --value 2>/dev/null || true)
                if [[ -n $source ]] &&
                    [[ $(timedatectl show --property=NTPSynchronized --value 2>/dev/null || true) == yes ]] &&
                    grep -Eq 'Packet count:[[:space:]]*[1-9][0-9]*' <<<"$status"; then
                    time_note "fresh source=$source, offset and NTP exchange:"
                    printf '%s\n' "$status"; return 0
                fi
                sleep 5
            done
            time_warn 'no NTP source answered a fresh timesyncd resynchronization'
            printf '%s\n' "$status" >&2; return 1
            ;;
        *) time_warn 'unknown saved time backend; refusing a guessed command'; return 1 ;;
    esac
}
time_main() {
    case "${1:-install}" in
        install) time_install ;;
        resync) time_resync ;;
        *) printf 'Usage: sudo bash time-sync.sh [install|resync]\n' >&2; return 1 ;;
    esac
}
if [[ ${YAPPERS_TIME_LIBRARY:-0} != 1 ]]; then time_main "$@"; fi
