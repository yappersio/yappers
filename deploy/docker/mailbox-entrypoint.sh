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

# The mailbox refuses a list without --mode private (and --mode private without a list), so the
# mode is always passed. It is also remembered in the data volume: a private mailbox whose list
# is lost or emptied (ALLOW_ACCOUNTS=",") stops here instead of silently starting public.
# Opening it on purpose takes HUB_MAILBOX_MODE=public (MAILBOX_MODE=public in compose).
accounts=$(printf '%s' "${HUB_MAILBOX_ALLOW_ACCOUNTS:-}" | tr ',;' '  ')
account_count=0
for account in $accounts; do
    account_count=$((account_count + 1))
done
saved_mode=
if [ -r "$data_dir/store.env" ]; then
    saved_mode=$(sed -n 's/^HUB_MAILBOX_MODE=//p' "$data_dir/store.env" | head -n 1)
fi
mode=${HUB_MAILBOX_MODE:-}
if [ -z "$mode" ]; then
    if [ "$account_count" -gt 0 ]; then
        mode=private
    elif [ -n "$saved_mode" ]; then
        mode=$saved_mode
    else
        mode=public
    fi
fi
case $mode in
    public | private) ;;
    *)
        echo "HUB_MAILBOX_MODE must be public or private, not '$mode'" >&2
        exit 1
        ;;
esac
if [ "$mode" = private ] && [ "$account_count" -eq 0 ]; then
    echo "this mailbox is private but no account is allowed (ALLOW_ACCOUNTS is empty or lost);" >&2
    echo "refusing to start it public. Set ALLOW_ACCOUNTS, or MAILBOX_MODE=public to open it on purpose." >&2
    exit 1
fi
if [ "$mode" = public ] && [ "$account_count" -gt 0 ]; then
    echo "ALLOW_ACCOUNTS is set but the mode is public; set MAILBOX_MODE=private or clear the list" >&2
    exit 1
fi
if [ "$mode" != "$saved_mode" ]; then
    umask 077
    printf 'HUB_MAILBOX_STORE_ID=%s\nHUB_MAILBOX_MODE=%s\n' "$store_id" "$mode" >"$data_dir/store.env"
fi

set -- hub-mailbox --data-dir "$data_dir" --store-id "$store_id" --bind-port "$bind_port" --mode "$mode"
if [ -n "${RELAY_DOMAIN:-}" ]; then
    set -- "$@" --relay-url "https://${RELAY_DOMAIN}"
fi
for account in $accounts; do
    set -- "$@" --allow-account "$account"
done
exec "$@"
