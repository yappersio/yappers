# Yappers

Yappers is a peer-to-peer messenger: Spaces with channels, direct messages and
groups, voice, screen share and small shared apps ("Yapps"), without a central
server that holds your messages. Devices talk to each other directly over
[iroh](https://github.com/n0-computer/iroh) QUIC connections. Relays only help
two devices reach each other, and an optional mailbox holds encrypted direct
messages for a device that is offline.

Yappers is alpha software (version 0.0.3). Wire and storage formats may still
change, and the code has not had an external security audit.

## Features

- **Direct messages and groups**, end-to-end encrypted, also delivered when the
  other side is offline.
- **Spaces** with text channels, voice rooms, forums, threads, roles and
  permissions.
- **Voice rooms, calls and screen share.**
- **Files and photos**, sent from device to device. Location data is removed
  from photos.
- **Polls, stickers and a soundboard.**
- **Yapps**: small sandboxed apps inside a chat, without internet access.
- **Bots** you run yourself, and AI agents over MCP with limited permissions and
  a visible AI mark.
- **Up to 32 devices** on one account, paired by QR code, with encrypted backups
  that friends can keep for you.
- **Private connection mode**, which keeps your IP address from other people.
- **Self-hosting** of the relay, the mailbox and the bot server.
- Seven looks and six languages, on Windows, macOS, Linux and Android. iOS is coming through TestFlight.

## How it works

- **Identity.** An account is a key pair restored from recovery words. Each
  device has its own key, authorized by the account.
- **Spaces.** Membership, roles and moderation are signed governance records.
  Every member validates them and reduces them to the same state.
- **Sync.** Space history and documents sync peer to peer between members.
- **Mailbox.** Direct messages for an offline device wait, end-to-end
  encrypted, on a mailbox service until that device fetches them.
- **Short codes.** Friend codes and invites resolve over pkarr DNS records.

## Repository layout

| Path | Contents |
| --- | --- |
| `crates/hub-core` | Protocol vocabulary, identifiers, limits and wire codecs |
| `crates/hub-crypto` | Account, device, session and vault cryptography |
| `crates/hub-viewbase` | Deterministic validation and trusted-view reduction |
| `crates/hub-store` | Durable storage: source chains, documents, inbox and outbox |
| `crates/hub-room` | Space governance, documents, moderation and durability |
| `crates/hub-net` | Iroh transport and protocol handlers |
| `crates/hub-app` | Product use cases and application state |
| `crates/hub-audio`, `crates/hub-audio-platform` | Live voice and stream audio, audio devices |
| `crates/hub-mailbox-store` | Mailbox custody with durable transactions |
| `crates/hub-link-preview` | Private link previews behind a mailbox host |
| `crates/hub-bot-host` | The bot host shared by the server and the desktop app |
| `crates/hub-self-update` | Signed self-updates for the headless server |
| `crates/hub-ops-stats` | Privacy-safe aggregate counters for operators |
| `crates/hub-scale-lab` | Cost measurements for large Spaces and accounts |
| `apps/desktop` | The desktop and mobile app (Tauri, React, TypeScript) |
| `apps/hub-mailbox`, `apps/hub-push-gateway` | Mailbox and push wake-up services |
| `apps/yappers-server` | Headless Space mirror and bot runtime |
| `apps/yappers-swarm` | Real-network bot swarm test |
| `apps/ops-stats-collector` | Local health collector for relays and services |
| `apps/dev-cli` | Development and integration-test harness |
| `apps/webxdc-samples`, `bots/` | Sample Yapps, the bot SDKs and example bots |
| `fuzz/`, `testdata/` | Fuzz targets and protocol test vectors |
| `vendor/iroh-blobs` | A patched copy of iroh-blobs (MIT or Apache-2.0) |

## Building from source

You need the Rust toolchain pinned in `rust-toolchain.toml` (1.91.0), Node 24,
and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for
your OS. On Debian or Ubuntu:

```bash
sudo apt install libwebkit2gtk-4.1-dev build-essential libxdo-dev libssl-dev \
  libayatana-appindicator3-dev librsvg2-dev libasound2-dev pkg-config
```

Check the workspace and build the frontend:

```bash
npm --prefix apps/desktop ci
npm --prefix apps/desktop run build:web
HUB_SWARM_HOOKS_BUILD=1 cargo check --workspace --locked
cargo check -p hub-desktop --locked
```

The workspace includes the swarm test harness, which turns on the desktop
crate's `swarm-hooks` feature; its build guard asks for `HUB_SWARM_HOOKS_BUILD=1`.
The second command checks the shipping desktop build without that feature.

Build the desktop app with `scripts/build-desktop.sh` (macOS and Linux) or
`scripts/build-desktop.ps1` (Windows). `scripts/check.sh` and
`scripts/check.ps1` run the formatting, type, build and test checks.

On Linux the app keeps its vault keys in the Secret Service keyring, so start it
from a graphical session with an unlocked keyring. To run several clients on one
machine, give each process its own data folder with `HUB_DATA_DIR`. Never point
two running processes at the same folder.

## Contributing and security

See [CONTRIBUTING.md](CONTRIBUTING.md), [SECURITY.md](SECURITY.md) and
[CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

## License

The code is licensed under the GNU Affero General Public License, version 3
only ([LICENSE](LICENSE)), with the additional terms under section 7 in
[ADDITIONAL-TERMS.md](ADDITIONAL-TERMS.md). The Yappers name, logo, mascot and
original artwork, look images and sounds are not covered by that license; see
[TRADEMARKS.md](TRADEMARKS.md) and [ARTWORK-NOTICE.md](ARTWORK-NOTICE.md).
Third-party components keep their own licenses; see
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
