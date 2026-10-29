# Yappers Windows installer

English and Turkish, picked in the language selector before the first page. English
comes preselected whatever Windows' language (owner rule); an update reuses the stored
choice. Every string lives in `English.nsh` and `Turkish.nsh`, Tauri's template strings
and the Yappers pages' alike. Both language choices display the root
[AGPL-3.0-only LICENSE](../../../../LICENSE), configured as
`bundle.licenseFile = "../../../LICENSE"` in `tauri.conf.json`. The retained
`terms-en.txt` and `terms-tr.txt` are product copy, not the installer license.
Build with the existing `npm run build` script in
`apps/desktop` (it runs `tauri build`). No crates, npm packages or NSIS plugins were
added. `Win32_System_Registry` enables APIs in the existing pinned Windows crate, used
by both Settings and the installer helper.

The custom template is the [Tauri CLI 2.11.4 NSIS template](https://github.com/tauri-apps/tauri/blob/tauri-cli-v2.11.4/crates/tauri-bundler/src/bundle/windows/nsis/installer.nsi)
(MIT/Apache-2.0). Its normal extraction, WebView2 installation, associations,
maintenance and uninstall behavior remain intact. Customization is confined to
the welcome/terms/finish copy, consent checkbox, delayed elevation for install
mode and install-generation file. Yappers page
functions live in `yappers-pages.nsh`, included after the upstream MUI pages.
Compare against that pinned upstream template when upgrading the Tauri CLI.

- The default mode is current user. The executable manifest requests user
  privileges. Choosing all users relaunches with `runas` only when needed.
- The three finish options default on. The existing NSIS `RunAsUser` helper
  calls the app's early `--configure-startup=on/off` switch to change the
  interactive user's `HKCU/Software/Microsoft/Windows/CurrentVersion/Run/Yappers`,
  including an elevated install. This helper never opens an account or window.
- Settings → About & diagnostics → Startup reads and toggles the same value.
- Uninstall leaves data intact unless its unchecked delete-data checkbox is
  selected. Its label explains loss of messages and device keys held only here.
  Autostart is removed on uninstall, preserved on update.
- The installer registers Yappers and its `io.yappers.app` shortcut AppUserModelID.
  It does not detect, uninstall or offer to upgrade old Hub installations.
  Development-device migration can be performed manually, per owner direction.

`sidebar.bmp` is 164×314, `header.bmp` is 150×57, both 24-bit. PNG counterparts
are kept for easy inspection. Background pixels come from the app's existing
Sky `art/renderPlace.ts` renderer with key `yappers-installer`, `sky-dark`; the
copied Yappers lockup and mark SVGs are composited above it. Icon PNG/ICO derive
from the copied `yappers-app-icon-indigo.svg`, which is also `icons/app-icon.svg`;
`node scripts/generate-app-icons.mjs` in `apps/desktop` regenerates every platform's
icons. The brand source is the owner's ignored
`.design/mascot-and-branding-concepts/yappers-logo` set.

`logo-motion.svg` is the existing motion asset's vector template, with ids fixed
to `intro`; `logo-motion.css` is copied from that same logo-motion set. The app
uses a one-shot chirp/hop, with no installer animation DLL. The generation beside
the installed executable is acknowledged in the selected store. Its in-app
introduction begins when the main window is revealed, stops within 1.5 seconds,
can be dismissed by click, Enter or Escape, and is skipped for reduced motion.
It runs independently of account/network startup. Its CSS stays in a shadow
root via an adopted stylesheet, preserving the app's CSP.

Build tools and verification outputs stay under this worktree's `target`.
The append-only run log is internal notes.
