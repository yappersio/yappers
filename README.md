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

Product and protocol authority lives in
[docs/foundation](docs/foundation/README.md). Phase execution plans live in
[docs/implementation](docs/implementation/README.md). The current checkpoint is
recorded in [STATUS.md](STATUS.md).

## Development

Install the Rust toolchain pinned by `rust-toolchain.toml`, then run:

```powershell
cargo fmt --all -- --check
cargo check --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
powershell -ExecutionPolicy Bypass -File scripts/docs-checks.ps1
```

The aggregate local gate runs the same checks in CI-ready order:

```powershell
powershell -ExecutionPolicy Bypass -File scripts/check.ps1
```

For local multi-client runs, give every process a distinct data directory:

```powershell
$env:HUB_DATA_DIR = "$PWD/.hub-data/client-a"
cargo run -p dev-cli -- store status
cargo run -p dev-cli -- account create
cargo run -p dev-cli -- account status
```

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

Licensed under either the [Apache License 2.0](LICENSE-APACHE) or the
[MIT License](LICENSE-MIT), at your option.
