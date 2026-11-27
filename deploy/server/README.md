# Run your own Yappers server (mirror + bots)

`yappers-server` is the headless Yappers node: it joins a space, mirrors it,
and runs bots. This guide covers the host install, Docker, updates, rollback,
backup, and removal.

## Placeholders the release owner fills

| Placeholder | Value |
| --- | --- |
| `{{RELEASES_BASE}}` | Base URL for release assets, for example `https://github.com/OWNER/REPO/releases/latest/download`. `install.sh` and the systemd files must be published there too. |
| `{{OWNER}}` | GitHub organization or user that owns the release repository. |
| `{{REPO}}` | GitHub repository name. |

The crate's default release API is
`https://api.github.com/repos/{{OWNER}}/{{REPO}}/releases/latest`.

## What a release publishes

- `yappers-server-<target-triple>` (or `.exe` on Windows)
- `yappers-server-<target-triple>[.exe].sig`
- `VERSION`
- `install.sh`
- `yappers-server.service`
- `yappers-server-update.service`
- `yappers-server-update.timer`

`VERSION` contains the release version. A single leading `v` is stripped, so
`v1.2.3` and `1.2.3` name the same release and the signed form is `1.2.3`. It
must match the release tag after that same normalization.

A `.sig` file is the base64 encoding of a 64-byte Ed25519 signature over this
exact message:

```text
b"yappers-server-update-v1\n" || version || b"\n" || target || b"\n" || sha256(binary)
```

`version` is the normalized release version from `VERSION`, `target` is the
exact target triple in the asset name, and `sha256(binary)` is the 32-byte
digest of the binary. Binding both version and target prevents an older signed
binary from being relabelled as a newer release, and prevents a signature made
for one platform from being reused on another.

To sign a release:

```sh
openssl dgst -sha256 -binary -out digest "$binary"
{
  printf 'yappers-server-update-v1\n'
  printf '%s\n' "$VERSION"
  printf '%s\n' "$TARGET"
  cat digest
} > signed-message
openssl pkeyutl -sign -inkey release-key.pem -rawin -in signed-message -out signature.bin
openssl base64 -A -in signature.bin -out "${binary}.sig"
```

The updater crate verifies that signature before staging an update. `install.sh`
reads `VERSION`, builds the same message, and verifies it with OpenSSL 3 when
available; when OpenSSL 3 is missing, it installs the binary and prints that the
first `yappers-server update --check` is responsible for signature verification.
Install OpenSSL 3 if you want the installer itself to reject a bad download.

## Install

As root, into `/usr/local/bin`:

```sh
curl -fsSL {{RELEASES_BASE}}/install.sh | sudo sh
```

As yourself, into `~/.local/bin`:

```sh
curl -fsSL {{RELEASES_BASE}}/install.sh | sh
```

With a systemd service and the weekly update check:

```sh
curl -fsSL {{RELEASES_BASE}}/install.sh | sudo sh -s -- --systemd --timer
```

`--systemd` creates the `yappers` system user and `/var/lib/yappers-server`, but
does not start the service until you initialize it:

```sh
sudo -u yappers env YAPPERS_SERVER_DATA=/var/lib/yappers-server yappers-server init
sudo systemctl start yappers-server
```

## First commands

```sh
yappers-server init
yappers-server join <invite>
yappers-server mirror on <space>
yappers-server bot add <bot> --space <space>
yappers-server run
```

Run `yappers-server bot add --help` for the bot-specific options. `run` is what
the systemd unit and the container entrypoint execute.

## Docker

Build the image from the repository root:

```sh
docker build -f deploy/docker/server.Dockerfile -t yappers/server .
```

Create `bots/` and put the data key where the container expects it, then run:

```sh
docker run -d --name yappers-server --restart unless-stopped \
  -v yappers-server-data:/var/lib/yappers-server \
  -v "$PWD/bots:/bots:ro" \
  -v "$PWD/yappers-server-key:/run/secrets/yappers-server-key:ro" \
  yappers/server
```

The key file must exist before the container starts. Generate it with
`yappers-server init` on a host install and copy the data key it creates.

Or use the `server` profile in `deploy/docker/docker-compose.yml`:

```sh
cd deploy/docker
mkdir -p secrets bots
# Put the data key at secrets/yappers-server-key.
DOMAIN=yappers.local docker compose --profile server up -d --build server
```

The compose file also defines the relay service, which needs `DOMAIN` to be set
even when only the server service starts. The compose server keeps
`/var/lib/yappers-server` in the `server-data` volume, mounts the key as a
Compose secret, mounts `./bots` read-only at `/bots`, and restarts unless
stopped. Override the host paths with
`YAPPERS_SERVER_KEY_SOURCE=/absolute/path/to/key` and
`YAPPERS_SERVER_BOTS_DIR=/absolute/path/to/bots`.

## Update and rollback

```sh
yappers-server update --check
sudo yappers-server update
sudo yappers-server rollback
```

Re-running `install.sh` also installs the latest release. The optional timer
runs `yappers-server update --check` weekly; it does not replace the running
binary without the caller's `update` command. The updater never executes a
downloaded file by itself.

## Data and the data key

The data directory is `YAPPERS_SERVER_DATA`; the systemd unit and the Docker
image use `/var/lib/yappers-server`. Docker stores it in the `server-data`
volume. The data key is the file named by `YAPPERS_SERVER_KEY_FILE`; the Docker
image sets `/run/secrets/yappers-server-key`.

Back up both:

```sh
sudo tar -C /var/lib/yappers-server -czf "yappers-server-data-$(date +%F).tgz" .
sudo cp /path/to/yappers-server-key "yappers-server-key-$(date +%F).backup"
```

**Losing the data key means starting fresh.** The existing data cannot be
decrypted or recovered, and the old invite links and space identity cannot be
restored. Keep an offline copy.

## Uninstall

System install:

```sh
sudo systemctl disable --now yappers-server.service yappers-server-update.timer 2>/dev/null || true
sudo rm -f /etc/systemd/system/yappers-server.service /etc/systemd/system/yappers-server-update.service /etc/systemd/system/yappers-server-update.timer
sudo systemctl daemon-reload
sudo rm -f /usr/local/bin/yappers-server
# This deletes the data and the key. Back them up first.
sudo rm -rf /var/lib/yappers-server
```

User install:

```sh
rm -f "$HOME/.local/bin/yappers-server"
```

Docker:

```sh
docker rm -f yappers-server
docker volume rm yappers-server-data
```

## Privacy

A bot can read every channel it is in. Members see a BOT badge next to its
messages. Mirroring copies the space's content to the server you run, so the
server operator can read it. Only mirror spaces whose members should trust that
operator.

## Signing a release

The update public key (`aQLkivKnkSRMANMAr2MIk+dQ8rTZwwOAdRgn1vw+DNI=`) is compiled into `crates/hub-self-update` and set in `install.sh`. The release owner keeps the private key offline. Sign each binary with:

```sh
python deploy/server/sign-release.py --key /path/to/update-signing.key \n  --version 0.0.2 --target x86_64-unknown-linux-gnu yappers-server
```

Publish the binary and its `.sig` together.
