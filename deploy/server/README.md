# Run your own Yappers server (mirror + bots)

`yappers-server` is the headless Yappers node that hosts many bots: each bot is its own
bot-flagged account that joins Spaces, can mirror them, and runs a script. This guide covers the host install, Docker, updates, rollback,
backup, and removal.

## Where releases come from

Releases are published to `yappersio/yappers-releases`. The crate's default release API is
`https://api.github.com/repos/yappersio/yappers-releases/releases/latest`.

## What a release publishes

- `yappers-server-<target-triple>` (or `.exe` on Windows)
- `yappers-server-<target-triple>[.exe].sig`
- `VERSION`
- `install.sh` (it carries the systemd units itself)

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
reads `VERSION`, builds the same message, and verifies it with OpenSSL 3. Without
OpenSSL 3 it stops and installs nothing; `--no-verify` installs the binary
unverified, which is not recommended. The systemd units `--systemd` and `--timer`
install are written from `install.sh` itself, never downloaded.

## Install

The Linux binary runs headless without ALSA, GTK or WebKit. Use a GNU/Linux
host with a recent glibc. The installer needs curl and OpenSSL 3 for a verified
download. After signature verification it checks the binary with `ldd` before
replacing any installed copy. It skips this check if `--no-verify` allows an
unverified download, since `ldd` can execute code from the file it inspects.

If a runtime package is missing, the installer lists the packages and asks
`Install the missing packages? [y/N]`. A piped install reads the answer from
`/dev/tty`. Declining, pressing Enter or having no terminal stops the install
and prints the command to run. The installer supports apt-get, dnf, pacman,
zypper and apk. It rechecks the libraries after installation and stops if the
loader still reports a missing or incompatible library. On Alpine the GNU
loader package alone may be insufficient for a particular release.

For unattended Linux installs, pass `--install-deps` to approve package
installation. Run as root or configure non-interactive sudo for the package
manager. This flag leaves signature verification unchanged.

```sh
curl -fsSL https://github.com/yappersio/yappers-releases/releases/latest/download/install.sh | sudo sh -s -- --install-deps
```

As root, into `/usr/local/bin`:

```sh
curl -fsSL https://github.com/yappersio/yappers-releases/releases/latest/download/install.sh | sudo sh
```

As yourself, into `~/.local/bin`:

```sh
curl -fsSL https://github.com/yappersio/yappers-releases/releases/latest/download/install.sh | sh
```

With the systemd service and the weekly update check:

```sh
curl -fsSL https://github.com/yappersio/yappers-releases/releases/latest/download/install.sh | sudo sh -s -- --systemd --timer
```

`--systemd` creates the `yappers` system user and `/var/lib/yappers-server/{config,data}`,
and enables the service without starting it. Create the server key first:

```sh
sudo -u yappers env YAPPERS_SERVER_CONFIG_DIR=/var/lib/yappers-server/config   YAPPERS_SERVER_DATA_DIR=/var/lib/yappers-server/data yappers-server init
sudo systemctl start yappers-server
```

Use the same user and directories for bot commands so the CLI reaches the service socket.
Keep managed scripts somewhere both the service and its bot user can read. The unit has a
private temporary directory and hides home directories.

```sh
server() {
    sudo -u yappers /usr/local/bin/yappers-server --config-dir /var/lib/yappers-server/config \
        --data-dir /var/lib/yappers-server/data "$@"
}
server bot create echo
server bot script set echo /srv/yappers/echo.py
server bot status echo
```

Linux per-user cleanup requires pidfds and a visible procfs in the server's PID namespace.
On a fresh disposable systemd VM with Python 3, run
`sudo bash deploy/server/test-systemd.sh "$PWD/target/debug/yappers-server"` to exercise
a trusted local build. The script installs and leaves the service and test bot on the VM.

The self-host relay and mailbox admin tool is `yappers-relay` (see `deploy/selfhost`); the
installer refuses to overwrite an old copy of it still named `yappers-server`.

## Folders, key and environment

| Variable | Meaning | Default |
| --- | --- | --- |
| `YAPPERS_SERVER_CONFIG_DIR` | `server.key`, the control socket (`control.sock`; Windows: `control.json`) | Linux `$XDG_CONFIG_HOME/yappers-server` (`~/.config/yappers-server`), macOS `~/Library/Application Support/yappers-server/config`, Windows `%APPDATA%\yappers-server` |
| `YAPPERS_SERVER_DATA_DIR` | each bot's folder `bots/<name>/` (its encrypted account, package, settings), `bots/sdk-*` | Linux `$XDG_DATA_HOME/yappers-server` (`~/.local/share/yappers-server`), macOS `.../yappers-server/data`, Windows `%LOCALAPPDATA%\yappers-server\data` |
| `YAPPERS_SERVER_KEY_FILE` | the server key file (a Docker or systemd secret) | `server.key` in the config folder |
| `YAPPERS_SERVER_PASSPHRASE` | a passphrase (at least 12 characters) used instead of a key file | unset |
| `YAPPERS_SERVER_SCRIPT_USER` | the prefix of the per-bot script users `<prefix>-1`, `<prefix>-2`, ... (Unix); each bot gets its own. The server needs CAP_SETUID, CAP_SETGID, CAP_CHOWN and CAP_KILL | `yappers-bot` in the systemd unit and the Docker image; unset elsewhere |
| `YAPPERS_SERVER_SHARED_SCRIPT_USER` | `1` lets a second bot be created on a host without per-bot users, accepting that bots can then reach each other's scripts. The hardened `bwrap` jail also needs it: it hides the config and data folders but still runs as the server user | unset |
| `YAPPERS_SERVER_LOG` | log filter, `tracing` syntax | `warn,yappers_server=info` |
| `YAPPERS_SERVER_RELEASES_URL` | another release API for `update` (a mirror); signatures are still checked | GitHub's latest release |

`--config-dir` and `--data-dir` override the variables. The two folders must not contain each
other, and the key file may not sit inside the data folder: a copied data folder alone opens
nothing.

The server key (or passphrase) seals every bot's data-at-rest key and account keys. `init`
creates `server.key` (32 random bytes as hex, mode 0600) unless a passphrase or another key
file is set. **Losing the key means starting fresh**: the data cannot be decrypted, and each
bot is created again and invited again.

## Commands

```sh
yappers-server init                                  # create the key and folders
yappers-server bot create <name> [--about ..] [--avatar <png>]
yappers-server bot script set <name> ./bot.mjs       # a script you manage
yappers-server bot script set <name> --from github:<owner>/<repo>/bots/examples/echo [--yes]
yappers-server bot join <name> <invite-link> [--mirror|--standard]   # mirror is the default
yappers-server bot leave <name> <space>
yappers-server bot mirror on <name> <space> [--files all|none|recent|recent:<days>] [--limit 25G|unlimited]
yappers-server bot mirror off <name> <space>
yappers-server bot list | show <name> | status <name> | logs <name> [--follow]
yappers-server bot start | stop | restart <name>
yappers-server bot owner pair <name>                 # a code for the owner's app
yappers-server bot owner approve <name> <account>    # after comparing the words
yappers-server bot owner allow-install <name> on|off # owners may install code (off)
yappers-server bot delete <name> [--yes]
yappers-server run                                   # foreground: every bot
yappers-server status                                # JSON: every bot's status
yappers-server update --check | update | update rollback
yappers-server version
```

While `run` is going, the other commands reach it over a private local control line; when it is
not running they open the bot themselves. A server bot joins a Space in mirror mode by default:
it becomes that Space's one mirror on this server (another bot that mirrored it hands over).
Mirroring needs the Space to give the bot's account the Mirror Space role (or Manage Space): ask
a Space admin after `bot join`; until then the mirror waits and is retried. A mirror keeps the
whole history it can read in every file mode; `--files` only limits which files it fetches.
Bots and packages are described in `docs/bots.md`.

## Docker

No source code is needed. Pull the published image (`ghcr.io/OWNER/yappers-server:<release tag>`,
`OWNER` is a placeholder until the images are published), or build it from the signed release
binary: the Dockerfile downloads `yappers-server` from the public releases repository and
verifies its signature with the update key, like the installer above.

```sh
cd deploy/docker
docker build --build-arg VERSION=v0.0.2 -f server.Dockerfile -t yappers/server .
```

The image has no GUI libraries; it carries `node` and `python3` for bots. Create the key on
the host, readable by root only. The container runs the server as root with every capability
dropped but SETUID, SETGID, CHOWN and KILL, and each bot's script as its own
`yappers-bot-<n>` (uids 10002 to 10033), which cannot read the key, the control socket, the
accounts or another bot's files.

**Upgrading from an earlier image**, which ran as uid 10001: the volume's files belong to that
uid. Recreate the volume (`docker volume rm yappers-server`, then `init` and the bots again), or
give it to root once: `docker run --rm -v yappers-server:/v debian:bookworm-slim chown -R 0:0 /v`.

```sh
mkdir -p secrets && openssl rand -hex 32 > secrets/yappers-server-key
sudo chown 0:0 secrets/yappers-server-key && sudo chmod 600 secrets/yappers-server-key
docker volume create yappers-server
caps="--cap-drop ALL --cap-add SETUID --cap-add SETGID --cap-add CHOWN --cap-add KILL --security-opt no-new-privileges:true"
run() { docker run --rm -it $caps -v yappers-server:/var/lib/yappers-server   -v "$PWD/secrets/yappers-server-key:/run/secrets/yappers-server-key:ro" yappers/server "$@"; }
run init
run bot create mirror
run bot join mirror <invite-link>
docker run -d --name yappers-server --restart unless-stopped $caps   -v yappers-server:/var/lib/yappers-server   -v "$PWD/secrets/yappers-server-key:/run/secrets/yappers-server-key:ro" yappers/server
docker exec yappers-server yappers-server bot mirror on mirror <space>
```

Or the `server` profile in `deploy/docker/docker-compose.yml` (put the key at
`deploy/docker/secrets/yappers-server-key` as above):

```sh
cd deploy/docker
export YAPPERS_VERSION=v0.0.2
DOMAIN=unused docker compose --profile server pull server
DOMAIN=unused docker compose --profile server run --rm server init
DOMAIN=unused docker compose --profile server up -d server
docker compose exec server yappers-server bot create mirror
docker compose exec server yappers-server bot join mirror <invite-link>
```

`DOMAIN` is only read by the relay service of the same file. Scripts you set by path
can live in `./bots`, mounted read-only at `/bots`
(`yappers-server bot script set echo /bots/echo.mjs`). Inside a container, update by
pulling or rebuilding the image; `update` is for host installs.

## Update and rollback

```sh
yappers-server update --check
sudo yappers-server update          # verified download, atomic swap, keeps the old binary
sudo systemctl restart yappers-server
sudo yappers-server update rollback # puts the previous binary back
```

Nothing updates on its own. The optional timer runs `update --check` weekly and only reports.
Re-running `install.sh` also installs the latest release.

## Backup

```sh
sudo tar -C /var/lib/yappers-server -czf "yappers-server-$(date +%F).tgz" .
```

Keep the key (`config/server.key`, or your secret or passphrase) in a separate, offline place.

## Uninstall

System install:

```sh
sudo systemctl disable --now yappers-server.service yappers-server-update.timer 2>/dev/null || true
sudo rm -f /etc/systemd/system/yappers-server.service /etc/systemd/system/yappers-server-update.service /etc/systemd/system/yappers-server-update.timer
sudo systemctl daemon-reload
sudo rm -f /usr/local/bin/yappers-server /usr/local/bin/yappers-server.previous
# This deletes the data and the key. Back them up first.
sudo rm -rf /var/lib/yappers-server
```

User install:

```sh
rm -f "$HOME/.local/bin/yappers-server" "$HOME/.local/bin/yappers-server.previous"
rm -rf "${XDG_CONFIG_HOME:-$HOME/.config}/yappers-server" "${XDG_DATA_HOME:-$HOME/.local/share}/yappers-server"
```

Docker:

```sh
docker rm -f yappers-server
docker volume rm yappers-server
```

## Security

`docs/bots.md` ("Security") says what a bot's code can and cannot reach. In short: with the
systemd unit or the Docker image, scripts run as `yappers-bot`, which reads its package and
nothing else of the server (the key comes as a systemd credential or a root-owned secret; the
config folder and accounts are 0700; the control socket answers only the server's user). On
a manual install without `YAPPERS_SERVER_SCRIPT_USER`, on macOS and on Windows, scripts run as
the server user and can read what it reads. Owners install code only where you ran
`bot owner allow-install <bot> on`.

## Privacy

A bot can read every channel it is in. Members see a BOT badge next to its
messages. Mirroring copies the space's content to the server you run, so the
server operator can read it. Only mirror spaces whose members should trust that
operator.

## Signing a release

The update public key (`aQLkivKnkSRMANMAr2MIk+dQ8rTZwwOAdRgn1vw+DNI=`) is compiled into `crates/hub-self-update` and set in `install.sh`. The release owner keeps the private key offline. Sign each binary with:

```sh
python deploy/server/sign-release.py --key /path/to/update-signing.key \
  --version 0.0.2 --target x86_64-unknown-linux-gnu yappers-server
```

Publish the binary and its `.sig` together.
