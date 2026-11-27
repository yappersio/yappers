#!/bin/sh
# Keeps a stable StoreId in the data volume and passes this host's mailbox flags.
set -eu

data_dir=${HUB_MAILBOX_DATA_DIR:-/var/lib/hub-mailbox}
bind_port=${HUB_MAILBOX_BIND_PORT:-7843}
mkdir -p "$data_dir"

store_id=${HUB_MAILBOX_STORE_ID:-}
if [ -z "$store_id" ] && [ -r "$data_dir/store.env" ]; then
    store_id=$(sed -n 's/^HUB_MAILBOX_STORE_ID=//p' "$data_dir/store.env" | head -n 1)
fi
if [ -z "$store_id" ]; then
    store_id=$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')
    umask 077
    printf 'HUB_MAILBOX_STORE_ID=%s\n' "$store_id" >"$data_dir/store.env"
fi
case $store_id in
    *[!0-9a-f]* | "")
        echo "invalid HUB_MAILBOX_STORE_ID; expected 32 lowercase hex characters" >&2
        exit 1
        ;;
esac
if [ "${#store_id}" -ne 32 ] || [ "$store_id" = "00000000000000000000000000000000" ]; then
    echo "invalid HUB_MAILBOX_STORE_ID; expected 32 lowercase hex characters" >&2
    exit 1
fi

set -- hub-mailbox --data-dir "$data_dir" --store-id "$store_id" --bind-port "$bind_port"
if [ -n "${RELAY_DOMAIN:-}" ]; then
    set -- "$@" --relay-url "https://${RELAY_DOMAIN}"
fi
if [ -n "${HUB_MAILBOX_ALLOW_ACCOUNTS:-}" ]; then
    accounts=$(printf '%s' "$HUB_MAILBOX_ALLOW_ACCOUNTS" | tr ',;' '  ')
    for account in $accounts; do
        set -- "$@" --allow-account "$account"
    done
fi
exec "$@"
