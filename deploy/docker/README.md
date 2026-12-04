# Self-host with Docker

Runs the same Yappers services as the systemd installer: `iroh-relay` (the relay),
`hub-mailbox` (offline delivery) and, optionally, `hub-push-gateway` (mobile wake-up
push), plus `yappers-server` (bots). You do not need the source code: the images contain the
signed release binaries of the public releases repository `yappersio/yappers-releases`, and
compose pulls them from `ghcr.io/<owner>/yappers-{relay,mailbox,push-gateway,server}:<version>`
(`<owner>` is whatever `YAPPERS_IMAGE_REGISTRY` names; see Settings). Images exist for
linux/amd64 and linux/arm64.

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
  small group.
- For the default TLS mode, an e-mail address for Let's Encrypt.

## Quick start

```bash
# Download docker-compose.yml (and server-link.sh) from the release or this folder, then:
export DOMAIN=relay.example.org
export EMAIL=you@example.org
export YAPPERS_VERSION=v0.0.2   # the release tag; or put it in a .env file
docker compose up -d
docker compose ps
```

Ports to open: 80/tcp, 443/tcp, 7842/udp (relay) and 7843/udp (mailbox). Nothing else is
published; the relay's metrics and the push gateway stay on loopback.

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
TLS_MODE=manual docker compose up -d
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
docker compose --profile push up -d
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
| `YAPPERS_VERSION` | `latest` | Image tag to run, the release tag such as `v0.0.2`; pin it |
| `YAPPERS_IMAGE_REGISTRY` | `ghcr.io/OWNER` | Registry path of the published images (placeholder until the owner publishes) |
| `DOMAIN` | required | Public DNS name of the relay and mailbox |
| `EMAIL` | empty | Let's Encrypt contact; required with `TLS_MODE=acme` |
| `TLS_MODE` | `acme` | `acme` or `manual` |
| `RELAY_HTTP_PORT` | `80` | Host port for the relay's HTTP listener |
| `RELAY_HTTPS_PORT` | `443` | Host port for HTTPS and WebSocket |
| `RELAY_QUIC_PORT` | `7842` | Host UDP port for QUIC address discovery |
| `MAILBOX_PORT` | `7843` | Host UDP port for direct mailbox connections |
| `ALLOW_ACCOUNTS` | empty | Comma- or semicolon-separated account IDs allowed to own a mailbox; a list makes the mailbox private |
| `MAILBOX_MODE` | derived | `public` or `private`; remembered in the mailbox volume. A private mailbox whose list is empty or lost refuses to start; set `public` to open it on purpose |
| `RELAY_ALLOW_ENDPOINTS` | empty | Comma-separated endpoint IDs (64 hex) allowed to use the relay: your devices and the mailbox. Empty allows nobody |
| `RELAY_PUBLIC` | `0` | `1` lets any endpoint use the relay, on your bandwidth |
| `HUB_MAILBOX_STORE_ID` | generated | 32 lowercase hex characters; leave empty to keep the volume's value |
| `HUB_MAILBOX_PUSH_GATEWAY` | empty | Push gateway URL; empty disables push |
| `HUB_MAILBOX_STATS_LISTEN` | empty | Loopback stats listener, for example `127.0.0.1:9465`; empty disables it |
| `RELAY_RX_BYTES_PER_SECOND` | `2097152` | Per-client receive limit |
| `RELAY_RX_BURST_BYTES` | `8388608` | Per-client receive burst |
| `APNS_KEY_ID`, `APNS_TEAM_ID`, `APNS_BUNDLE_ID` | empty | APNs provider identifiers |
| `FCM_PROJECT_ID` | empty | FCM project identifier |

## Public or private mailbox

The mailbox is **public** by default: anyone may sign up for an allocation. To make it
**private**, set `ALLOW_ACCOUNTS` to your account IDs (Settings > Mailbox > Advanced) and
recreate it with `docker compose up -d`; friends still deliver with their grants. The entrypoint
passes `--mode private` (or `public`) to the mailbox and remembers the mode in the volume: if a
private mailbox later loses its list (an empty or mistyped `ALLOW_ACCOUNTS`), it refuses to
start instead of opening up. To go public again on purpose, set `MAILBOX_MODE=public`. This is
the same switch as `--mode public|private` with `--allow-account` in the systemd installer.
(The mailbox itself does not yet remember the mode in its store; the entrypoint and the
installer do.)

## Who may use the relay

The relay accepts **only the endpoints you list** (`RELAY_ALLOW_ENDPOINTS`), so a stranger
cannot spend your server's bandwidth; `iroh-relay` has no total egress or connection cap of its
own, so this list is the cap. The mailbox connects to the relay too: after the first start, add
its ID, and your devices' IDs, then recreate the relay:

```bash
docker compose logs --no-log-prefix mailbox | grep mailbox_endpoint_id
export RELAY_ALLOW_ENDPOINTS=<mailbox id>,<device id>,...
docker compose up -d relay
```

Friends reach you through your relay only if it is public (`RELAY_PUBLIC=1`); they also reach
you directly, and through the mailbox. A public relay uses your uplink for anyone: keep it to a
server with bandwidth to spare, and limit it with the host firewall below or `tc`.

## Abuse limits and firewall

Docker publishes ports by DNAT, so that traffic skips the host's `input` chain: a host
firewall written for the systemd layout (`deploy/firewall/nftables.conf.tmpl`) never sees it.
`deploy/firewall/docker-ratelimit.nft` limits new connections for the published ports with the
same rates as the systemd installer (web TCP 80/443: 30/s burst 60; relay QUIC UDP 7842: 50/s
burst 100; mailbox UDP 7843: 20/s burst 40 per source), IPv6 sources grouped by /64, in
dynamic sets that live in kernel memory only (nothing logged or stored). It is its own nft
table (`inet yappers_docker`) with only drop rules at `forward` and `input` priority
`filter - 10`, so it runs before Docker's iptables-nft rules and `DOCKER-USER`, never flushes
anything and does not change what Docker, ufw or your provider firewall accept. Forwarded
traffic is matched by the original destination port, so list your host ports, not the
container's.

```bash
cd deploy/firewall                       # the folder next to docker/ in a checkout; or fetch the two files
sudo nft -c -f docker-ratelimit.nft      # parse only
sudo install -m 0644 docker-ratelimit.nft /etc/yappers-docker-ratelimit.nft
sudo install -m 0644 docker-ratelimit.service /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now docker-ratelimit.service
sudo nft list table inet yappers_docker  # dynamic sets fill as clients connect
```

If you changed `RELAY_HTTP_PORT`, `RELAY_HTTPS_PORT`, `RELAY_QUIC_PORT` or `MAILBOX_PORT`,
edit the port numbers in both chains of the file first. Remove it with
`sudo systemctl disable --now docker-ratelimit.service`. The same ruleset also applies when you
run the images with `docker run -p`. Besides this, open only the four ports above in the
provider firewall.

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

Change `YAPPERS_VERSION` to the new release tag and recreate the containers:

```bash
export YAPPERS_VERSION=v0.0.3
docker compose pull
docker compose up -d
```

Include `--profile push` (and `--profile server`) in both commands when you run those.
Images are immutable per tag, so rolling back is setting the old tag again, as long as the
old version accepts the stored data (see below).

**Before 1.0 there are no migrations.** A release that changes a stored format
can refuse to start on old data. Back up first, then wipe the volumes and set the
mailbox up again:

```bash
docker compose down -v   # deletes all three named volumes
```

The new mailbox gets a new StoreId and keys, so every device must add the new
server link.

## Build the images yourself (optional)

If the images are not published yet, or you prefer to build them, the Dockerfiles in this
folder build from the release binaries only (no source): each downloads its binary from
`https://github.com/yappersio/yappers-releases/releases/download/<tag>/`, checks it, and
copies it into a `debian:stable-slim` image that runs as a non-root user (the `server`
image runs as root with only the capabilities it needs to drop to its bot users).

- `hub-mailbox`, `iroh-relay`, `hub-push-gateway`: the release's `SHA256SUMS.sig` is verified
  with the update public key first (made by `deploy/server/sign-release.py --sums`), then the
  file `<name>-linux-<x86_64|aarch64>` must match its line in that `SHA256SUMS`, or the build
  fails.
- Every build also reads the release's `VERSION` file and refuses a release whose version is
  not the requested tag.
- `yappers-server`: the Ed25519 signature `yappers-server-<arch>-unknown-linux-gnu.sig` is
  verified with the update public key (needs OpenSSL 3, installed in the build stage), the
  same check as `deploy/server/install.sh`.

```bash
YAPPERS_VERSION=v0.0.2 docker compose -f docker-compose.yml -f docker-compose.build.yml up -d --build
```

The build needs network access to github.com and the Debian mirrors. The base image is
pinned by digest in the Dockerfiles; move it with `DEBIAN_IMAGE=debian:stable-slim@sha256:<digest>`
after a review (look the digest up with `docker buildx imagetools inspect debian:stable-slim`). To use another releases repository,
set the build argument `RELEASES_REPO=owner/name`.

## Publishing the images (maintainers)

The workflow `.github/workflows/docker-images.yml` builds the multi-arch images from an
existing release and pushes them to GHCR. It only runs when started by hand (**Actions >
Docker images > Run workflow**, enter the release tag). Nothing is published automatically.
After the first push, set each package's visibility to public in the GitHub package
settings, and replace `ghcr.io/OWNER` in `docker-compose.yml` with the real owner.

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
