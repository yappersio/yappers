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
app: `gallery-link-maps` mounts `test/gallery/LinkMapsSection.tsx` (the applied look's link
maps in every state: a Space mixed, alone, with 20 and with 34 people online, a call with the
reader's laptop, the device maps); `gallery-tokens` and `gallery-picker` mount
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
| `syncing-space` | As `default`, plus two placeholder Spaces still syncing from another device (`ScopedSpaceListResponse.syncing`): one still connecting, one that has waited long enough to say so. |
| `link-map-mixed` | As `default`, with Tokyo Crew's presence scripted (`fixtures/link-maps.mjs`): three direct sessions (37, 15 and 78 ms), one relayed (140 ms), one member online without a session, one offline. Opens `#general`. |
| `link-map-alone` | As `default`, with nobody but this device reachable in Tokyo Crew. Opens `#general`. |
| `link-map-crowd` | As `default`, plus "Fifty Friends": 50 members with international, long and hex-id names, 12 direct, 4 relayed, 18 online without a session, 15 offline. Opens its `#general`. |
| `link-map-voice` | As `voice-connected`, with this account's laptop in the Lounge too (a second device of the reader, through a relay). Opens `#general`. |

## Fixtures

All timestamps derive from one base time (`BASE_TIME_MS`), and every id from a
readable label, so the same screen renders the same way on every run.

- **Spaces** (`fixtures/spaces.mjs`): Tokyo Crew (Aiko owns it, Deniz is an
  Admin; categories, an announcement channel with a topic, a private `#mods`,
  unread counts, a mention, the Lounge voice channel with four participants:
  one who speaks, one muted, one deafened and one reached through a relay;
  two pending join requests, a ban), Istanbul (Deniz owns it; a little
  Turkish), Hub Dev (Deniz holds the Contributor role: a read-only
  `#releases` with a topic and a pinned message, a two-line `#dev` topic
  exercising the `\n` line break, a hidden private channel, a message whose
  key is still pending), Night Owls (its avatar still has to be fetched),
  Film Club (no avatar, a read-only announcement channel).
- **Messages** (`fixtures/tokyo-messages.mjs`, `fixtures/other-messages.mjs`):
  48 messages from six people in Tokyo Crew's `#general`, in grouped runs,
  with an edit, a deletion, image and file attachments, two pinned messages,
  and Deniz's own messages in `delivered` and `sent` states.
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
presence and typing, channel access, roles, moderation, join and invite,
category, search, attachment (no real files: `preview-files.mjs` generates the bytes
`scoped_preview_attachment` answers, a picture, a tone or a canned source by file name) and mailbox
command, over state that mutations really change, emitting `app-state-changed`
invalidations, `scoped-voice-changed`, a `scoped-voice-speaking` set that moves
every 650 ms while this device is in a voice channel, and
`scoped-typing-changed`. `dm-backend.mjs` gives each friend a conversation of
its own. `pairing-backend.mjs` mocks the joiner side of device pairing
(`start_device_pairing` and its two siblings) with a scripted session, since a
real pairing needs a second device.

### Wave 3: channels, reactions, pins, presence and typing (S37, S41, S42, S44, S45)

Mocked here to match master's backend (`backend-dto-contract.md`). Every
field is real, mutable state, never a hardcoded number a later read could
contradict.

**Not folded into the existing DTOs.** `ScopedSpaceListResponse.syncing` is
the contract's planned home for the `syncing-space` scenario's placeholder
rows, but `scoped_list_spaces` still answers its real shape byte for byte:
its bridge parser (`scopedSpacesBridge.ts`'s `parseScopedSpaceListResponse`)
is strict (`exactKeys`) and "frozen" (`ownership.json`) -- no redesign
package may edit it, and an unrecognized key throws "shape is invalid"
rather than being ignored. `archived` (`ScopedSpaceSummaryDto`), `topic`/
`pinnedCount` (`ScopedChannelSummaryDto`) and `reactions`/`pinned`
(`ScopedMessageDto`) landed on the real bridge with master's wave B2, so they
are folded straight into `scoped_list_spaces`, `scoped_space_channels`,
`scoped_channel_messages` and `scoped_search_messages` themselves now. Until
`syncing` lands too, its state answers through its own small command
instead, for a caller to fetch alongside the original read and merge by id:

- `scoped_syncing_spaces()` -> `{ syncing }` (the `syncing-space` scenario's
  two placeholder rows; every other scenario answers `[]`).

**New commands, safe as designed** (no existing parser reads them, so their
shape is free to match the contract exactly):

- `scoped_update_channel({ spaceId, channelId, name?, topic? })` sets the
  channel's name and/or topic (an empty `topic` clears it); needs
  `manage_channels`. `scoped_delete_channel({ spaceId, channelId })` removes
  it (also needs `manage_channels`); an open view of it then reads
  `scoped_not_found`, same as any other unknown channel id.
- `scoped_rename_space({ spaceId, name })` needs `manage_space`.
  `scoped_delete_space({ spaceId })` is owner-only and irreversible: it
  archives the Space and drops the owner from its members, so it disappears
  from the owner's own list while other members keep theirs and see it in
  their own `scoped_list_spaces` summary as `archived`.
- `scoped_set_reaction({ spaceId, channelId, messageId, emoji, present })`:
  reacting needs only channel read access, unconditionally (the contract's
  `add_reactions`, on by default, so a read-only announcement reader may
  still react -- it is not itself a member of the closed, also-frozen
  permission enum `scopedValidation.ts`'s `SCOPED_PERMISSIONS` does not know
  yet, so it is never serialized into a permissions array).
  `scoped_message_reactors({ ..., emoji, limit })` answers at most 100
  account ids. `scoped_pin_message` / `scoped_unpin_message({ spaceId,
  channelId, messageId })` need `delete_others_messages`.
  `scoped_pinned_messages({ spaceId, channelId })` answers the newest 50, in
  the contract's full message shape (reactions and all).
- `scoped_space_presence(spaceId)` answers every member's `online`,
  `lastSeenMs` and `link` (`{ path, rttMs }`, `rttMs` only for a "direct
  session" peer, never for a relayed one): derived from membership and this
  device's own connected voice channel, not stored, so it needs no per-member
  fixture data and stays deterministic. `get_presence_settings()` /
  `set_presence_settings({ shareStatus, typingIndicators })` are the per-device
  settings behind its `sharing` field. `scoped_set_typing({ spaceId,
  channelId, typing })` accepts a writable channel's composer state; the
  preview has no second account to echo it back to.
- `scoped-presence.mjs` also scripts one peer (`night-lucas`) typing in the
  Night mockup's `#general` (`scoped-typing-changed`), on and off every
  ~3.9 s, advanced by the same shared tick as the voice speaking set. Every
  other world stays silent, so its screenshots stay stable.

Fixture data for the mockup worlds' reactions and pins mirrors the concept
mockups' own `reacts`/`pins` fields 1:1 wherever they land on a message this
harness already models (`fixtures/mockups.mjs`); a mockup that shows none for
its active channel (horizon, pixel) is mirrored as none.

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

## Fidelity: implemented screen against its concept mockup

```powershell
node e2e/preview/fidelity.mjs --experience sky --state chat --port 1430
```

Measures how far a screen is from its approved concept
(`docs/design/mockups/<exp>/index.html`, 1:1 by owner decision). One run
freezes and captures the mockup state (`#chat`, `#voice` or `#portal`) and
the matching catalogue scenario (`mockup-<exp>-chat` or `-voice`, in the
experience's look, English) at 1440x900, then writes
`e2e/preview/out/<--out>/<exp>-<state>[-<p>]/` with `report.md`,
`report.json`, `mockup.png`, `app.png`, `side-by-side.png`, `overlay.png`
(50 % onion skin), `diff.png` (a thresholded YIQ heatmap over the dimmed
mockup, the worst tiles numbered) and `boxes.png` (each out-of-tolerance
element: mockup box cyan, app box magenta dashed). It prints one summary line
per run (`mapped elements in tolerance / total, pixel mismatch %`), writes
them all to `out/<--out>/summary.txt`, and exits 1 when any mapped element is
missing or out of tolerance, 2 on a tool error.

Options: `--experience a,b|all`, `--state chat,voice,portal|all`, `--look`
(one experience; defaults to the mapping's look), `--port`, `--scale`,
`--at 0.25,0.5,0.75|still` (portal fractions; `still` is the mockup's own
`#portal` frame), `--time <ms>` (the virtual moment; 1200 by default),
`--threshold` (per-pixel YIQ threshold, 0.1), `--out` (`fidelity`),
`--determinism` (captures both pages twice and reports whether the PNGs are
identical; a differing second capture is kept as `*-again.png`) and
`--outline` (writes `mockup-outline.txt` and `app-outline.txt`, every
visible element with its classes, anatomy hooks and box: what you read to
name selectors).

**Element deltas are the main instrument.** `fidelity/<exp>.json` lists
pairs `{ "label", "mockup": "<selector>", "app": "<selector>", "states"? }`
(`states` defaults to chat and voice); the first match of each selector is
compared. Geometry (x, y, width, height, effective corner radii) within
1 px; borders and shadows structurally (layer count, inset, offsets, blur,
spread within 0.5 px, colours); opacity within 0.01; background colour and
gradient stops; and, when either side holds text of its own, font family
(declared, and the platform font CDP says really rendered it), size, weight,
line height, letter spacing and text colour, all exact. Colours are resolved
to RGBA through a canvas and compared with CIEDE2000 (under 1 is equal) plus
alpha. A selector that matches nothing is an error on that side. The file
also holds `look`, optional `timeMs`, and `portal`: `still` (the mockup's
frozen fraction), `mockupUrl` (`{p}` is replaced), `mockupSeek` (a function
body of `p` evaluated in the mockup) and `appTrigger` (the switcher item the
app travels through).

**How a pack uses it.** Run it for its experience and states, open
`report.md`, fix the worst element first (the table is sorted by severity),
rerun; add pairs as it builds screens until every visible element of the
mockup states is mapped, and move app selectors to the anatomy hooks
(`data-scope`, `data-part`) its screens add. The loop is done when the run
exits 0; the pixel mismatch and the worst tiles show what is still unmapped.

**How freezing works** (`fidelity-page.mjs`). An init script, installed
before any page script runs, replaces `Date`, `performance.now`, timers,
`requestAnimationFrame`, `requestIdleCallback` and `Math.random` (seeded)
with a virtual clock. The mockup runs on it from its first line: its scripted
sequences, rAF loops and timers advance only in virtual frames of 1/60 s, up
to `--time`. The app boots on real time (its router settle wait and backend
latency need it; intervals are held), then switches to the virtual clock and
runs frames until its mocked backend's answers have landed. On both sides
every CSS animation, transition, Web Animation and SMIL timeline that is
running is paused and posed at its virtual age: the ones present from the
start are exactly `--time` old, so ambient loops match phase for phase. Each
side then waits for fonts and for every `<img>` and CSS image to decode. A
portal frame comes from the mockup's still or seek on one side, and from the
engine's `window.__HUB_PORTAL__.freeze(kind, p)` plus a click on
`appTrigger` on the other. The browser runs with software raster on one
thread, sRGB output and greyscale text.

**What cannot be frozen.** Night's portal script is closed in an IIFE: only
its still (p = 0.5) is reachable. A mockup's scripted events are replayed
only up to `--time`: the default shows the state before the first one;
seeking a portal with a mockup's render function skips the side effects its
own travel loop runs (content swaps, the sheets' rise). The app's live state
(voice speaking set, relative times) is the one its fixtures give at boot.
Software raster of CSS `filter` layers (night) and of down-scaled images can
differ by a few pixels between two page loads (at most a few dozen levels in
one channel, below the default threshold), so `--determinism` is exact on
most pages and reports the residue where it is not.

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
resolves, and plays every joiner pairing script (`npm run test:unit`). The
wave-3 additions above have no bridge wrapper yet, so their tests call
`backend.invoke(command, args)` directly (the same mechanism a typed wrapper
would use) -- channel and Space settings, reactions and pins, presence and
its settings, the Night mockup's scripted typist (`backend.tick()`, as the
voice tests already do), and the `syncing-space` scenario's placeholder rows.
`src/dev/previewUrl.test.ts` covers the URL contract in isolation.
