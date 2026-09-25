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
npm run dev:preview
```

Then open <http://127.0.0.1:1430/>. URL parameters:

| Parameter | Meaning |
| --- | --- |
| `scenario=<name>` | Which fixture variant to load (below); `default` when absent or unknown. |
| `route=<path>` | Product route to open once the account is active, e.g. `/spaces`, `/settings/mailbox`. |
| `theme=<id>` | Sets `data-theme="<id>"` on `<html>` for the coming theme engine. |
| `delay=<ms>` | Every read waits this long before answering (any scenario). |
| `clock=live` | Keep the real clock; by default time starts at the fixtures' base time. |

Routes: `/home`, `/people`, `/messages`, `/messages/classic/<accountId>`,
`/spaces`, `/spaces/<spaceId>`, `/spaces/<spaceId>/channels/<channelId>`,
`/devices`, `/activity`, `/settings` and `/settings/<section>` (`general`,
`profile`, `appearance`, `language`, `privacy`, `contribution`, `voice`,
`mailbox`, `desktop`, `devices`, `about`). Ids are derived from readable keys
(`previewIds` in `index.mjs`): run `node e2e/preview/capture.mjs --list` to
print a ready URL for every route.

In the devtools console, `__HUB_PREVIEW__.backend.invoke(command, args)` calls
the scoped backend directly.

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

## Backend

`installTauriMock` (`../product-shell-mock.mjs`) answers the account, friends,
activity and settings commands as it does for the other harnesses, and hands
every command it does not know to `scoped-backend.mjs`: every scoped, voice,
channel access, roles, moderation, join and invite, category, search,
attachment (metadata only, no real files) and mailbox command, over state that
mutations really change, emitting `app-state-changed` invalidations,
`scoped-voice-changed` and a `scoped-voice-speaking` set that moves every
650 ms while this device is in a voice channel. `dm-backend.mjs` gives each
friend a conversation of its own. Device pairing (`start_device_pairing` and
its two siblings) stays unmocked: it needs a second device.

## Capture screenshots

```powershell
cd apps/desktop
node e2e/preview/capture.mjs
```

Reuses a preview server on port 1430 or starts one, then screenshots every
case to `e2e/preview/out/<scenario>--<route>--<theme>-<scheme>--<WxH>.png`
(gitignored) with headless Microsoft Edge through playwright-core, or the
visual harness's bundled Chromium when Edge is missing. The default cases cover
every route each scenario makes sense on, in the dark color scheme, at
1440x900 and 1024x700. Options: `--scenario a,b`, `--route a,b` (route keys
from `--list`), `--viewport 1280x800`, `--theme a,b`, `--scheme dark,light`,
`--browser edge|chromium`, `--settle <ms>` (wait before each shot, 1500 by
default) and `--list`.

## Tests

`src/dev/previewScopedBackend.test.ts` runs every mocked response through the
real bridge parsers, checks that mutations change state and that scenarios
select their variants (`npm run test:unit`).
