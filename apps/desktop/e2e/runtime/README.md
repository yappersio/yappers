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

Harness clients run off-screen, unfocused and outside the taskbar
(`HUB_E2E_BACKGROUND=1`, runtime-e2e builds only); the job supervisor also asks
Windows to show them without activation. A default notification run never
summons a window; it samples the native foreground after every launch and step
and stops when a client owns it. Reads use the timeline's own mark-read command.

`--foreground` restores on-screen windows that the smoke summons. It adds the
viewed-channel read and the in-view mention and DM silence checks. It takes the
owner's keyboard and mouse focus for minutes: run it only when asked.

The smoke uses isolated accounts and captures would-be notices without OS
toasts, including one with show-content off. It waits for committed IndexedDB
state before restart and closes all owned clients. Steps 1-7 gate. Step 8 is OFF
by default; add `--paired-device-read` to open its third window. It records
`expected-pending` plus `observed: pass/fail`. Cleanup and external-request
failures always fail.

Deep-links takes the owner's focus by design (a link must bring the window to
the front), so it refuses to run without `--foreground`: run it only when asked.
It installs `npm --prefix apps/desktop run build:runtime-e2e -- --nsis` output,
or `HUB_DEEP_LINK_INSTALLER`; add `--build` to run that build first.
Both Windows install/staging wrappers require `-InstallerPath` from the same
build; installed payloads must match that isolated runtime binary before CDP can
start. The Windows updater proof is described in `scripts/prove-windows-updater.mjs`.
Traces and captures stay under ignored `target/desktop-notifications-runtime-smoke/`.
