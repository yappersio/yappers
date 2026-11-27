# Self-host with Docker

Runs the same Yappers services as the systemd installer: `iroh-relay` (the relay),
`hub-mailbox` (offline delivery) and, optionally, `hub-push-gateway` (mobile wake-up
push). Each image is built from this checkout with the versions the scripts pin.

This is the Docker layout, not the systemd layout. There is no pkarr server here,
and the mailbox keeps its data in a named volume instead of `/var/lib/yappers-mailbox`.

## What you need

- Docker Engine 24 or newer with Compose v2.
- A DNS name whose A record (and AAAA record if you use IPv6) points at the server.
- Ports 80/tcp, 443/tcp, 7842/udp and 7843/udp reachable from the internet. Open
  them in the provider firewall too.
- At least 8 GiB of free disk for the mailbox's fixed reserve, plus room for the
  images and the relay's certificate cache.
- 1 vCPU and 1 GB of RAM is enough to run the services for a household or a
  small group. Building the Rust images needs more memory; build on a machine
  with 4 GB of RAM or swap, or build elsewhere and copy the images.
- For the default TLS mode, an e-mail address for Let's Encrypt.

## Quick start

```bash
cd deploy/docker
export DOMAIN=relay.example.org
export EMAIL=you@example.org
docker compose up -d --build
docker compose ps
```

The relay obtains and renews its own Let's Encrypt certificate. It needs
`DOMAIN` and `EMAIL`, and the name must point here before the first start.
The mailbox starts after the relay's health check passes.

Show the mailbox's startup values and build the link the app expects:

```bash
docker compose logs --no-log-prefix mailbox | ./server-link.sh "$DOMAIN"
```

In Yappers, open **Settings > Relays > Add your server**, paste the
`yappers-server:` line, press **Test**, then **Use this server**. Do it on each
device. The link is rebuilt from the mailbox's current startup values.

`docker compose logs mailbox` also shows `mailbox_store_id`,
`mailbox_service_key`, `mailbox_endpoint_id` and `mailbox_describe_reply`.
Keep the mailbox volume: it holds the StoreId, endpoint key, service signing
key and databases.

## TLS

`TLS_MODE` is `acme` by default. Set `TLS_MODE=manual` to use your own
certificate instead:

```bash
mkdir -p certs
# Put the full chain and its private key here:
#   certs/default.crt
#   certs/default.key
sudo chown 10001:10001 certs/default.crt certs/default.key
chmod 0644 certs/default.crt
chmod 0600 certs/default.key
TLS_MODE=manual docker compose up -d --build
```

The container runs as uid 10001, so it must be able to read both files. On
Docker Desktop the bind mount usually ignores host ownership; if `chown` is not
available, `chmod 0644` both files is the fallback. The certificate must cover
`DOMAIN`.

Port 80 serves the relay's captive-portal check, not an HTTPS redirect. Port
443 carries HTTPS, WebSocket and the ACME TLS-ALPN challenge. Do not publish
the metrics listener: it stays on loopback.

## Push gateway (optional)

The gateway is off by default because it needs provider credentials. It shares
the mailbox's network namespace and listens on `127.0.0.1:8450`, matching the
systemd unit; the mailbox reaches it over loopback, and no port is published.
The image entrypoint creates the gateway's HPKE key once in its named volume.

```bash
mkdir -p secrets
# Put the APNs .p8 key and the FCM service-account JSON here:
#   secrets/apns.p8
#   secrets/fcm.json
sudo chown 10001:10001 secrets/apns.p8 secrets/fcm.json
chmod 0600 secrets/apns.p8 secrets/fcm.json

export APNS_KEY_ID=ABCDE12345
export APNS_TEAM_ID=TEAM123456
export APNS_BUNDLE_ID=io.yappers.app
export FCM_PROJECT_ID=yappers-12345
export HUB_MAILBOX_PUSH_GATEWAY=http://127.0.0.1:8450
docker compose --profile push up -d --build
docker compose logs push-gateway
```

Set the APNs values only when you use APNs, and `FCM_PROJECT_ID` only when you
use FCM. The gateway exits if neither provider is configured. On first start it
prints `push_gateway_public_key` and `push_gateway_key_id`; pin them in the app
build as described in [`deploy/hub-push-gateway/README.md`](../hub-push-gateway/README.md).
Without the gateway, leave `HUB_MAILBOX_PUSH_GATEWAY` empty to keep push off, or
point it at the official gateway. Never expose the gateway's loopback listener.

Because the gateway shares the mailbox's network namespace, apply mailbox and
gateway changes together with `docker compose --profile push up -d` rather than
restarting only the mailbox container.

## Settings

Pass these as environment variables or put them in a Compose `.env` file next
to `docker-compose.yml`.

| Variable | Default | Meaning |
|---|---|---|
| `DOMAIN` | required | Public DNS name of the relay and mailbox |
| `EMAIL` | empty | Let's Encrypt contact; required with `TLS_MODE=acme` |
| `TLS_MODE` | `acme` | `acme` or `manual` |
| `RELAY_HTTP_PORT` | `80` | Host port for the relay's HTTP listener |
| `RELAY_HTTPS_PORT` | `443` | Host port for HTTPS and WebSocket |
| `RELAY_QUIC_PORT` | `7842` | Host UDP port for QUIC address discovery |
| `MAILBOX_PORT` | `7843` | Host UDP port for direct mailbox connections |
| `ALLOW_ACCOUNTS` | empty | Comma- or semicolon-separated account IDs allowed to own a mailbox; empty is open |
| `HUB_MAILBOX_STORE_ID` | generated | 32 lowercase hex characters; leave empty to keep the volume's value |
| `HUB_MAILBOX_PUSH_GATEWAY` | empty | Push gateway URL; empty disables push |
| `HUB_MAILBOX_STATS_LISTEN` | empty | Loopback stats listener, for example `127.0.0.1:9465`; empty disables it |
| `RELAY_RX_BYTES_PER_SECOND` | `2097152` | Per-client receive limit |
| `RELAY_RX_BURST_BYTES` | `8388608` | Per-client receive burst |
| `APNS_KEY_ID`, `APNS_TEAM_ID`, `APNS_BUNDLE_ID` | empty | APNs provider identifiers |
| `FCM_PROJECT_ID` | empty | FCM project identifier |

## Data and backups

| Volume | Holds |
|---|---|
| `yappers-selfhost_relay-data` | Let's Encrypt certificate cache |
| `yappers-selfhost_mailbox-data` | StoreId, endpoint and service keys, message databases |
| `yappers-selfhost_push-gateway-data` | Gateway HPKE key |

Back up the mailbox while it is stopped, so the database files are consistent:

```bash
docker compose stop mailbox
docker run --rm \
  -v yappers-selfhost_mailbox-data:/data:ro \
  -v "$PWD":/backup \
  debian:bookworm-slim \
  tar czf /backup/mailbox-$(date +%F).tar.gz -C /data .
docker compose start mailbox
```

If you run the push profile, stop `push-gateway` with the mailbox and bring both
back with `docker compose --profile push up -d`.

Keep `store.env`, `endpoint.key`, `service.key`, `mailbox.redb` and
`admission.redb` together. The service key is the pin devices trust; an endpoint
key alone cannot restore that identity. Back up the push gateway volume too if
devices have pinned its public key. The relay volume only saves a certificate
fetch after a restore.

## Upgrade

```bash
git pull
docker compose build --pull
docker compose up -d
```

Include `--profile push` in the last two commands when you run the gateway.

**Before 1.0 there are no migrations.** A release that changes a stored format
can refuse to start on old data. Back up first, then wipe the volumes and set the
mailbox up again:

```bash
docker compose down -v   # deletes all three named volumes
```

The new mailbox gets a new StoreId and keys, so every device must add the new
server link.

## Remove

```bash
docker compose down      # stop and remove the containers; keep the volumes
docker compose down -v   # also delete the relay, mailbox and push-gateway data
```

Add `--profile push` to either command when you run the gateway.

## Health

- Relay: `docker compose ps` shows healthy when `http://127.0.0.1/generate_204`
  answers inside the container. The HTTPS health endpoint is
  `https://DOMAIN/healthz` from outside.
- Mailbox: there is no HTTP health listener. `docker compose ps` shows the
  container state, and the logs show a complete startup when
  `mailbox_describe_reply=` appears.
- Push gateway: `docker compose ps` checks `GET /health` on its loopback
  listener.

See [`deploy/selfhost/README.md`](../selfhost/README.md) for the systemd layout,
the privacy limits of these services, and the push gateway's trust model.
