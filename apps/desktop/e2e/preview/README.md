# Preview harness

A dev-only way to open every screen of the desktop app in an ordinary browser,
with a mocked Tauri backend and realistic, deterministic data, so the UI can be
built and reviewed screen by screen and captured as screenshots. Nothing here
ships: `src/main.tsx` loads the preview only when `import.meta.env.DEV` is true
and the `preview` mode's `.env.preview` sets `VITE_HUB_PREVIEW=1`, through a
dynamic import a production build drops.

## Run it

```powershell
cd apps/desktop
npm run dev:preview -- --port 1430
```

(1430 is the owner's own manual-preview port; a package agent uses the port
its brief assigns, e.g. `-- --port 1421`.) Then open
<http://127.0.0.1:1430/>. URL parameters (parsed by
`src/dev/previewUrl.ts`):

| Parameter | Meaning |
| --- | --- |
| `scenario=<name>` | A committed world (below) or a scenario-catalogue id (`e2e/preview/scenarios/*.mjs`, hub-rebuild-plan.md 6.3); `default` when absent or unknown. A catalogue id carries its own route, and its own steps unless `run=` overrides them. |
| `route=<path>` | Product route to open once the account is active, e.g. `/spaces`, `/settings/mailbox`; overrides a catalogue id's own route. |
| `look=<id>` | One of the nine look ids (e.g. `sky-light`, `night-dark`); applied through the real appearance pipeline once the app mounts (`src/dev/previewLook.ts`). `theme=` is the same parameter under its old name. |
| `locale=<en\|tr>` | The UI language; seeds `hub.locale.v1` before mount. |
| `delay=<ms>` | Every read waits this long before answering (any scenario). |
| `clock=live` | Keep the real clock; by default time starts at the fixtures' base time. |
| `run=<name>` | Runs a named step list from the scenario's catalogue entry (`runs`) instead of its default `steps`; `run=none` runs no steps. |
| `freeze=1`, `p=<0..1>` | Reserved for the portal engine's frame freeze (P1D); not consumed by anything yet. |

Routes: `/home`, `/people`, `/messages`, `/messages/classic/<accountId>`,
`/spaces`, `/spaces/<spaceId>`, `/spaces/<spaceId>/channels/<channelId>`,
`/devices`, `/activity`, `/settings` and `/settings/<section>` (`general`,
`profile`, `appearance`, `language`, `privacy`, `contribution`, `voice`,
`mailbox`, `desktop`, `devices`, `about`). Ids are derived from readable keys
(`previewIds` in `index.mjs`): run `node e2e/preview/capture.mjs --list` to
print a ready URL for every case capture.mjs would shoot.

A scenario id starting with `gallery-` mounts a gallery page instead of the
app: `gallery-tokens` and `gallery-picker` mount
`shared/theme/TokenGallery.tsx`; `gallery-primitives`, `gallery-overlays`,
`gallery-art` and `gallery-composites` mount today's
`test/PrimitiveFixture.tsx` until their owner builds a gallery of its own.

In the devtools console, `__HUB_PREVIEW__.backend.invoke(command, args)` calls
the scoped backend directly; `__HUB_PREVIEW__.pairing.setNextPairingScript(name)`
picks which pairing-backend.mjs script the next `start_device_pairing` plays
(`PAIRING_SCRIPT_NAMES`); `__HUB_PREVIEW__.ready` is a promise a scenario's
steps and capture.mjs wait on before touching the page;
`__HUB_PREVIEW__.setLook(look)` runs a real, committed experience switch;
`__HUB_PREVIEW__.run(steps)` and `.t(key)` are what a catalogue entry's
`steps` execute with (role- and catalog-key-addressed, so they work in
either locale).

## Scenarios

| Name | What it shows |
| --- | --- |
| `default` | Deniz, connected, with friends, direct messages, activity and five Spaces. |
| `voice-connected` | As `default`, with this device in Tokyo Crew's Lounge and the voice panel up; opens `#general`. |
| `empty` | A new account: no Spaces, friends, messages or activity; opens `/spaces`. |
| `new-space` | One freshly created Space, Sunday Hikes, with no messages; opens its `#general`. |
| `loading` | As `default`, but every read answers after 30 s (`delay` overrides). |
| `error` | As `default`, but scoped reads fail with typed codes (the Space list answers). |
| `onboarding` | No account yet: the onboarding flow, with the hand-off animation. |
| `offline` | Network down, mailbox degraded: sends stay "sent", voice and fetches fail. |
| `startup` | The app snapshot never answers: the startup screen. |

## Fixtures

All timestamps derive from one base time (`BASE_TIME_MS`), and every id from a
readable label, so the same screen renders the same way on every run.

- **Spaces** (`fixtures/spaces.mjs`): Tokyo Crew (Aiko owns it, Deniz is an
  Admin; categories, an announcement channel, a private `#mods`, unread counts,
  a mention, the Lounge voice channel with four participants: one who speaks,
  one muted, one deafened and one reached through a relay; two pending join
  requests, a ban), Istanbul (Deniz owns it; a little Turkish), Hub Dev (Deniz
  holds the Contributor role: a read-only `#releases`, a hidden private
  channel, a message whose key is still pending), Night Owls (its avatar still
  has to be fetched), Film Club (no avatar, a read-only announcement channel).
- **Messages** (`fixtures/tokyo-messages.mjs`, `fixtures/other-messages.mjs`):
  48 messages from six people in Tokyo Crew's `#general`, in grouped runs,
  with an edit, a deletion, image and file attachments, and Deniz's own
  messages in `delivered` and `sent` states.
- **People and direct messages** (`fixtures/people.mjs`, `fixtures/direct.mjs`):
  eight friends with profiles and statuses, a pending request, a blocked
  account, per-friend histories, network activity and content settings.
- **Crowd** (`fixtures/crowd.mjs`, opt-in with `buildPreviewWorld(scenario, { crowd: true })`,
  or a catalogue entry's `crowd: true`): a generated stress-test population --
  30 Spaces (including Book Club and Aile), 40 people with international
  names (Turkish, Japanese, German, Portuguese, Spanish, Nigerian, Korean,
  English), a 500-member Space ("Five Hundred") whose one channel has 600
  messages with edits, deletions, an attachment mid-transfer, attachments
  with long bidi names, and English and Turkish text with emoji and very
  long words. The local account is a member of every crowd Space.
- **Pairing** (`fixtures/pairing.mjs`, driven by `pairing-backend.mjs`): the
  fixed code and named scripts (`default`, `expired`, `failed`, `recovery`,
  `discardRequired`) a joiner pairing session plays through
  `resume_device_pairing`.

## Backend

`installTauriMock` (`../product-shell-mock.mjs`) answers the account, friends,
activity and settings commands as it does for the other harnesses, and hands
every command it does not know to `scoped-backend.mjs`: every scoped, voice,
channel access, roles, moderation, join and invite, category, search,
attachment (metadata only, no real files) and mailbox command, over state that
mutations really change, emitting `app-state-changed` invalidations,
`scoped-voice-changed` and a `scoped-voice-speaking` set that moves every
650 ms while this device is in a voice channel. `dm-backend.mjs` gives each
friend a conversation of its own. `pairing-backend.mjs` mocks the joiner side
of device pairing (`start_device_pairing` and its two siblings) with a
scripted session, since a real pairing needs a second device.

`installTauriMock` also takes `initial.latencyMs` (the preview harness passes
60, with small deterministic jitter: `product-shell-mock.mjs`'s own
mulberry32, not `Math.random()`, so runs stay reproducible) as a baseline read
latency on every command, and a general `window.__HUB_TEST__.holdNext(command)`
/ `releaseNext(command)` (next to the existing `failNext` and the specific
holds) that holds the *next* call to `command` -- any command, scoped ones
included -- until released, for loading, pending and late-arrival shots
(`space-portal-late-arrival` holds the destination's first
`scoped_channel_messages`).

## Capture screenshots

```powershell
cd apps/desktop
node e2e/preview/capture.mjs --port 1430
```

Reuses a preview server on the given port or starts one, then screenshots
every case to `e2e/preview/out/<--out>/<scenario>--<route>--<look>-<scheme>--<locale>--x<scale>--<WxH>.png`
(gitignored) with headless Microsoft Edge through playwright-core, or the
visual harness's bundled Chromium when Edge is missing, plus one contact
sheet per scenario (every requested look side by side) as
`<scenario>--contact-sheet.html`. Waits out a `motion.mjs` run before
starting (section 6.4's machine-wide lock). The default cases cover every
route each scenario makes sense on, in the dark color scheme, at 1440x900
and 1024x700.

Options: `--scenario a,b|package:P5|all` (a committed world, a catalogue id,
every catalogue id a package's `scenarios/*.mjs` module owns, or everything),
`--route a,b` (route keys from `--list`, for a bare-world scenario only --
a catalogue id already carries its own route), `--look a,b|all` (or its
alias `--theme`), `--locale en,tr`, `--scale 1,1.25`, `--out <dir>` (under
`e2e/preview/out/`, default `manual`), `--viewport 1280x800`,
`--scheme dark,light`, `--browser edge|chromium`, `--settle <ms>` (wait
before each shot, 1500 by default), `--list`, and the accessibility flags of
section 6.5: `--keyboard` (walks Tab stops, shoots each, fails on a missing
accessible name or focus ring), `--forced-colors`, `--reduced-motion`,
`--material solid`, `--zoom <n>`, `--browser-keys` (presses Hub's
accelerators), `--layout-shift`.

## Motion check

```powershell
node e2e/preview/motion.mjs --port 1430 --transitions route-change,dialog-open --cpu 1,4 --scale 1,1.25,1.5
```

Section 6.4: a machine-wide lock (`%TEMP%/hub-motion.lock`, stale after
20 minutes), a CPU-busy sample that refuses to start above 25% unless
`--force`, and headed Edge (`channel: "msedge"`, never headless) with CDP
throttling. Most transition names in the plan belong to systems later
packages build (the portal engine, the experience packs); until then, only
the ones that already exist in today's UI run for real (see the
`TRANSITIONS` registry) -- the rest report "not wired yet" rather than
fabricate a pass.

## Verification and commits

`node e2e/preview/check-owned.mjs --package <id>` runs `tsc --noEmit` and
fails only on diagnostics in files `ownership.json` assigns to that package
(section 6.1). `node e2e/preview/commit-owned.mjs --package <id> -m <message-file>`
is the only way a package commits while every agent shares one worktree
(section 2.2); the orchestrator runs this, never a package agent.

## Tests

`src/dev/previewScopedBackend.test.ts` runs every mocked response through the
real bridge parsers, checks that mutations change state, that scenarios
select their variants, that the crowd fixture adds and the catalogue
resolves, and plays every joiner pairing script (`npm run test:unit`).
`src/dev/previewUrl.test.ts` covers the URL contract in isolation.
