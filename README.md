# Hub

Hub is an early-stage Rust application for secure peer-to-peer friendship,
device sync, and durable packet delivery. Iroh provides live transport; Hub
defines account identity, device authorization, encrypted packets, receipts,
retrying outboxes, and offline mailbox semantics.

The current repository is an implementation scaffold. Protocol and storage
formats are not stable yet.

## Workspace

- `hub-core`: protocol types, ids, versions, and validation errors.
- `hub-crypto`: account, device, session, and vault cryptography.
- `hub-store`: durable source chains, inbox, outbox, and indexes.
- `hub-viewbase`: deterministic validation and materialized account views.
- `hub-net`: Iroh endpoints and modular ALPN handlers.
- `hub-app`: product use cases and application state.
- `apps/dev-cli`: development and integration-test harness.

The current execution plan is the [public MVP plan](docs/mvp-plan.md).
Unchanged product and protocol principles live in the
[archived foundation](.archive/foundation/README.md); historical implementation
references live in the [archived phase plans](.archive/implementation/README.md).
The plan explicitly supersedes selected older product scopes and requires M01
to update affected ADR contracts before implementation. Current checkpoints are
[backend/release](STATUS.md) and [desktop frontend](apps/desktop/STATUS.md).

## Development

Install the Rust toolchain pinned by `rust-toolchain.toml`, then run:

```bash
cargo fmt --all -- --check
cargo check --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
./scripts/docs-checks.sh
```

The aggregate local gate runs the same checks in CI-ready order:

```bash
./scripts/check.sh
```

On Windows, use `scripts/check.ps1` and `scripts/docs-checks.ps1` from
PowerShell.

### Linux desktop

Tauri requires Linux WebKitGTK and native build dependencies. On Debian or
Ubuntu, install the current [official Tauri prerequisites](https://v2.tauri.app/start/prerequisites/):

```bash
sudo apt update
sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file \
  libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev python3
```

Hub stores platform vault keys in the user's Secret Service keyring. Start the
desktop from a graphical login with an available, unlocked keyring; it does not
fall back to plaintext or password storage when Secret Service is unavailable.

```bash
export HUB_DATA_DIR="$PWD/.yappers-data/linux-desktop"
npm --prefix apps/desktop ci
./scripts/dev-desktop-linux.sh
```

The wrapper requires an absolute `HUB_DATA_DIR` so npm cannot reinterpret a
relative client store from a different working directory.

Tauri automatically merges `src-tauri/tauri.linux.conf.json` on Linux, as
documented in its [platform-specific configuration guide](https://v2.tauri.app/develop/configuration-files/).

On a tested RTX 5080 Wayland system, WebKitGTK exited with `Error 71 (Protocol
error)` unless NVIDIA explicit synchronization was disabled. The desktop binary
detects NVIDIA Wayland sessions at startup and sets `__NV_DISABLE_EXPLICIT_SYNC=1`
only when the caller has not already defined it, so an explicit caller value
always wins. See Tauri's [official Linux graphics troubleshooting guide](https://v2.tauri.app/develop/debug/linux-graphics/).
`WEBKIT_DISABLE_DMABUF_RENDERER=1` is an additional troubleshooting fallback,
not a default set by the binary.

To install a source build for the current user, with a launcher entry, icon
and the `yappers://` link handler (for distributions without deb or rpm,
such as Arch), run:

```bash
./scripts/install-linux.sh
```

It builds the deb payload and copies it under `~/.local` instead of `/usr`.
`--skip-build` reuses the last build; `--uninstall` removes the app and leaves
the account data directory in place. Release AppImages are built on Ubuntu
22.04 by the release workflow; an AppImage built on a newer distribution such
as Arch needs that distribution's glibc.

On the current Wayland + Hyprland development host, run the native tray
lifecycle smoke from the same unlocked graphical session:

```bash
./scripts/linux-tray-smoke.sh
```

The smoke owns an isolated temporary data directory, closes the native window,
uses the StatusNotifier context menu to restore it, invokes managed `Quit`, and
reopens the same data directory to prove clean lock release. This is
current-host evidence, not a general Linux support claim. Tauri documents that
[tray icon click events are unsupported on Linux while the context menu remains available](https://v2.tauri.app/learn/system-tray/),
so the smoke exercises `Open Hub` and `Quit` through that native menu.

The full native onboarding smoke additionally requires Hyprland, AT-SPI,
PyGObject bindings for AT-SPI and Secret Service, and a prebuilt
`target/debug/dev-cli`. From the same unlocked graphical session, run:

```bash
./scripts/linux-onboarding-smoke.py
```

It drives create, backup verification, restart unlock, seed import, and imported
account restart through the product UI. Test-owned XDG state and account stores
stay below one temporary root; successful cleanup restores the exact Secret
Service baseline. Its result is current-host evidence only.

For local multi-client runs, give every process a distinct data directory:

```bash
export HUB_DATA_DIR="$PWD/.yappers-data/client-a"
cargo run -p dev-cli -- store status
cargo run -p dev-cli -- account create
cargo run -p dev-cli -- account status
```

In PowerShell, set the same variable with
`$env:HUB_DATA_DIR = "$PWD/.yappers-data/client-a"`.

`account import` reads the mnemonic from a hidden terminal prompt, or from
bounded stdin when automated. Mnemonics are never accepted as command-line
arguments. `--json` output omits secret material; `account create --json` is
rejected before initialization because its one-time backup must be shown.

Never point two live processes at the same `HUB_DATA_DIR`. The application is
required to enforce an exclusive process lock on the effective data directory.

## Security

Hub is under active development and has not received a security audit. Do not
use it to protect valuable production data or keys. See the
[threat model](docs/security/threat-model.md) for current boundaries and known
limitations.

## License

Project code is licensed under [AGPL-3.0-only](LICENSE). The Yappers name, logo, mascot and
original artwork are reserved under [TRADEMARKS.md](public/TRADEMARKS.md) and
[ARTWORK-NOTICE.md](public/ARTWORK-NOTICE.md).
