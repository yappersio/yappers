# Local notification smoke

Build an unsigned test binary, then run the smoke from the repository root:

```powershell
$env:CARGO_TARGET_DIR='C:/Users/user/Desktop/iroh-hub/.worktrees/_targets/notif-e2e'
npm --prefix apps/desktop run build:runtime-e2e
$env:HUB_E2E_NETWORK_MODE='local'
npm --prefix apps/desktop run test:notifications-runtime -- --run unique-name
```

The builder uses offline cargo, three jobs, `--features runtime-e2e`, a separate target,
and disabled updater endpoints. Signing configuration is refused. Product builds
never enable this feature and clear inherited `WEBVIEW2_*` overrides at startup.
The harness refuses binaries without the compiled runtime notice-sink marker.

The smoke opens ordinary app windows and needs foreground access for read checks.
It uses isolated local accounts, captures would-be native notices without OS toasts,
waits for committed IndexedDB state before restart, and closes its owned clients.
Steps 1–7 gate the result; step 8 is informational `expected-pending` while sibling
manual read markers remain per-device. Cleanup and external-request failures always fail.
Traces and captures stay under the ignored `target/desktop-notifications-runtime-smoke/`.
