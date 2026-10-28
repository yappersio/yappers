# Local notification smoke

Replace `<worktree>` with the checkout path and use an unsigned build environment:

```powershell
$env:CARGO_TARGET_DIR='<worktree>/.targets/runtime-e2e'
npm --prefix apps/desktop run build:runtime-e2e
$env:HUB_E2E_NETWORK_MODE='local'
npm --prefix apps/desktop run test:notifications-runtime -- --run unique-name
```

The builder uses offline cargo, three jobs, an isolated target and disabled updater
endpoints. Windows builds use `runtime-e2e`; Linux also enables `webdriver`. Signing
variables are refused, even when empty. Product builds clear `WEBVIEW2_*` overrides.
Every native CDP entrypoint uses the runtime default and checks its feature marker.

The smoke opens ordinary app windows, needs foreground access for read checks,
uses isolated accounts and captures would-be notices without OS toasts. It waits
for committed IndexedDB state before restart and closes all owned clients.
Steps 1-7 gate. Step 8 is OFF by default; add `--paired-device-read` to open its
third window. It records `expected-pending` plus `observed: pass/fail`. Cleanup
and external-request failures always fail.

Deep-links builds an unsigned runtime-e2e NSIS fixture before installation.
Both Windows install/staging wrappers require `-InstallerPath` from
`npm --prefix apps/desktop run build:runtime-e2e -- --nsis`; installed payloads
must match that isolated runtime binary before CDP can start.
The signed Windows updater verifier has no CDP driving: manually install/start
its signed fixture and trigger the update, then it checks installed version/hash.
Traces and captures stay under ignored `target/desktop-notifications-runtime-smoke/`.
