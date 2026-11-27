#!/usr/bin/env bash
# Prints the yappers-server: link for a mailbox started by docker-compose.yml.
# Usage: docker compose logs --no-log-prefix mailbox | ./server-link.sh relay.example.org
set -Eeuo pipefail

domain=${1:-${DOMAIN:-}}
if [[ -z $domain ]]; then
    echo "usage: docker compose logs mailbox | $0 <domain>" >&2
    exit 2
fi

log=$(cat)
last() { sed -n "s/^.*$1=//p" <<<"$log" | tail -n 1; }
store=$(last mailbox_store_id)
key=$(last mailbox_service_key)
entry=$(last mailbox_catalog_entry)
if [[ ! $store =~ ^[0-9a-f]{32}$ || ! $key =~ ^[0-9a-f]{64}$ || ! $entry =~ ^([0-9a-f]{2})+$ ]]; then
    echo "no complete mailbox startup in the input; start the mailbox and try again" >&2
    exit 1
fi

here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=../selfhost/install.sh
YAPPERS_SELFHOST_LIBRARY=1 source "$here/../selfhost/install.sh"
valid_domain "$domain" || die "'$domain' is no DNS name"

work=$(mktemp)
trap 'rm -f -- "$work"' EXIT
printf '{"storeId":%s,"serviceKey":%s,"catalogEntry":%s}\n' \
    "$(hex_bytes "$store")" "$(hex_bytes "$key")" "$(hex_bytes "$entry")" >"$work"
server_link "$domain" "$work" 0
