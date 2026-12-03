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
| `locale=<en\|tr\|de\|es\|fr\|pt-BR>` | The UI language; seeds `hub.locale.v1` before mount. |
| `delay=<ms>` | Every read waits this long before answering (any scenario). |
| `clock=live` | Keep the real clock; by default time starts at the fixtures' base time. |
| `run=<name>` | Runs a named step list from the scenario's catalogue entry (`runs`) instead of its default `steps`; `run=none` runs no steps. |
| `lock=set\|locked\|sealed` | Where the device's app password and lock start (`app-lock-backend.mjs`, test round 1, T30): `set` -- a password (`hub-preview`), unlocked; `locked` -- locked, the keys open; `sealed` -- a fresh start, the keys sealed (the startup prompt). Absent: no password, the app as it always was. `&failures=N` starts with N wrong entries behind it (the next wrong one waits 250 ms x 2^N). `__HUB_PREVIEW__.appLock.outside.lock()`, `.unlock()` and `.removePassword()` do to the device what a second window would. |
| `deadhand=panic,duress,inactivity` | Which deadhand triggers start on (`deadhand-backend.mjs`, test round 1, T44; needs `lock=set`, a password stands under every trigger). `&words=none` starts a device that holds no recovery words (the proof can only be another device), `&otherDevice=none` an account with no other device, `&shortcut=busy` a system that refuses every shortcut. `__HUB_PREVIEW__.deadhand.press("Control+Alt+KeyP")` plays a press of the panic shortcut; the recovery phrase is the first twelve words of the usual test phrase (`abandon ability able ...`), the duress password `duress-preview`. A wipe hides the page and never answers, as the window hides and the app restarts. |
| `requests=<0..5>` | Exactly that many pending friend requests (Sam, the second Aiko, Noah, Riku, Hana in that order) instead of the default two. |
| `relayLabels=off` | Commits Relay's icon-only header row before mount (Settings > Appearance > Tab labels); the header audit then expects icons at every width. |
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
either locale; a name is found as a substring of the accessible name, and again ignoring case by
the locale's rules, so a Turkish word that opens with a dotted capital still finds its lowercase
place in a label).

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
| `onboarding-ready` | A ready account finishing profile setup, then the finalization step while the mailbox signup solves work. |
| `mailbox-signup` | As `default`, while the mailbox signup solves a 12-bit offer: Settings > Mailbox shows the calm progress note. |
| `mailbox-signup-busy` | As `mailbox-signup`, with a 16-bit offer: the note adds the busy line. |
| `offline` | Network down, mailbox degraded: sends stay "sent", voice and fetches fail. |
| `network-starting` | As `default`, with the network still starting (it never comes up): the friend code and Space codes show the look's network loader. Opens `/home`. |
| `network-cold-start` | As `default`, from a cold start: the first snapshot says `stopped` (as the backend does until its first start ends), and the network runs after 5 s. The loader shows, never the "not ready" error. Opens `/home`. |
| `startup` | The app snapshot never answers: the startup screen. |
| `syncing-space` | As `default`, plus three Spaces still being fetched (`ScopedSpaceListResponse.syncing`, 0.0.1 test #75): one still connecting with no name, "Old Crew" waiting for an online member, and "Film Archive" that no member served for over a day. Each opens its status and offers Try again and Leave. |
| `link-map-mixed` | As `default`, with Tokyo Crew's presence scripted (`fixtures/link-maps.mjs`): three direct sessions (37, 15 and 78 ms), one relayed (140 ms), one member online without a session, one offline. Opens `#general`. |
| `link-map-alone` | As `default`, with nobody but this device reachable in Tokyo Crew. Opens `#general`. |
| `link-map-crowd` | As `default`, plus "Fifty Friends": 50 members with international, long and hex-id names, 12 direct, 4 relayed, 18 online without a session, 15 offline. Opens its `#general`. |
| `link-map-voice` | As `voice-connected`, with this account's laptop in the Lounge too (a second device of the reader, through a relay). Opens `#general`. |
| `dm-call-incoming` | As `default`, with Aiko ringing this device: the incoming call card over Tokyo Crew's `#general`. |
| `dm-call-incoming-in-voice` | As `voice-connected`, with Aiko ringing this device: the card says accepting leaves the Lounge. |
| `dm-call-ringing-out` | As `default`, with this device calling Aiko: her conversation shows the calling view, then "Ringing" once her device rings. |
| `dm-call-in-call` | As `default`, four minutes into a call with Aiko: the in-call view in her conversation and "In call with Aiko" in the nav footer. |
| `dm-call-log` | As `default`, with the calls this device kept with Aiko as lines in her conversation (missed, 12:04 long, declined, unanswered). |
| `screen-share-away` | As `default`, with Aiko sharing her screen in Tokyo Crew's Lounge: the LIVE badge in the channel list's voice rows, one click to watch. Opens `#general`. |
| `screen-share-voice` | As `voice-connected`, with Aiko sharing her screen in the Lounge: LIVE tiles with Watch, the stream stage, and this device's own share to try (Share screen, the Go Live modal). Opens the Lounge. |
| `screen-share-privacy` | As `voice-connected`, in privacy mode: the Go Live modal offers 720p and 1080p at 30 fps at most and says fewer viewers are fed directly. Opens the Lounge. |
| `screen-share-unsupported` | As `voice-connected`, on a device that cannot capture the screen (`capture` is `none`): no Share screen button anywhere, Aiko's stream still watchable. Opens the Lounge. |
| `screen-share-native` | As `screen-share-voice`, on a Mac (`capture` is `native`, SS8): Go live asks the backend to show the system's picker and capture natively, which the preview answers at once; the live panel has no local preview. Opens the Lounge. |
| `screen-share-native-denied` | As `screen-share-native`, with Screen Recording not allowed: Go live is refused with `screen_share_capture_denied`, and the modal says where to allow it, with Open Settings. Opens the Lounge. |
| `screen-share-dm` | As `dm-call-in-call`, with Aiko sharing her screen in the call: the DM call view shows "Aiko is sharing their screen" with Watch. |
| `message-body` | As `default`, with a `#message-lab` channel added to Tokyo Crew and Aiko's conversation replaced (`fixtures/message-body.mjs`): every kind of message text (markup, code blocks, spoilers, quotes, links, an IDN look-alike and a user name in an address, images, a YouTube card, a video card, Space invitation cards in every state, mentions) and replies in every state. Opens `#message-lab`. |
| `space-relays-privacy` | As `default`, in privacy mode: a Space's relays (Film Club's, opened from its Space relays button) show the "Trust this Space's relay" switch with its one-line hint (R7-4). The catalogue ids `space-relays-trust` and `space-relays-trust-standard` open that dialog in and out of privacy mode. |
| `space-relays-changed` | As `space-relays-privacy`, with Film Club's relay changed since this device trusted it: the switch is off and says the relay changed. Catalogue id `space-relays-trust-changed`. |

## Fixtures

All timestamps derive from one base time (`BASE_TIME_MS`), and every id from a
readable label, so the same screen renders the same way on every run.

- **Spaces** (`fixtures/spaces.mjs`): Tokyo Crew (Aiko owns it, Deniz is an
  Admin; categories, an announcement channel with a topic, a private `#mods`,
  unread counts, a mention, the Lounge voice channel with four participants:
  one who speaks, one muted, one deafened and one reached through a relay;
  two join links (Kenji's and Deniz's own), four pending join requests (Hana through Kenji's
  link with a note, Deniz's friend Ada through Deniz's link, a new account named "Aiko Tanaka" with
  a note, an unnamed one), a ban), Istanbul (Deniz owns it; a little
  Turkish), Hub Dev (Deniz holds the Contributor role: a read-only
  `#releases` with a topic and a pinned message, a two-line `#dev` topic
  exercising the `\n` line break, a hidden private channel, a message whose
  key is still pending), Night Owls (its avatar still has to be fetched),
  Film Club (no avatar, a read-only announcement channel, and a newer account that signed the
  friend Lina's exact name and posts in `#reviews`).
- **Messages** (`fixtures/tokyo-messages.mjs`, `fixtures/other-messages.mjs`):
  48 messages from six people in Tokyo Crew's `#general`, in grouped runs,
  with an edit, a deletion, image and file attachments, two pinned messages,
  and Deniz's own messages in `delivered` and `sent` states.
- **People and direct messages** (`fixtures/people.mjs`, `fixtures/direct.mjs`):
  eight friends with profiles and statuses, two pending requests (Sam's, and one from a newer
  account under the friend Aiko's exact name), a blocked
  account, per-friend histories, network activity and content settings.
- **Profile photos** (`fixtures/avatars.mjs`, `fixtures/people.mjs`; test round 1, T9): six friends
  (Aiko, Kenji, Sofia, Mert, Ada, Lina) hold a small PNG portrait, made without a canvas, that
  `profile_avatar` answers as raw bytes (`product-shell-mock.mjs`); their contact profiles and their
  Space member rows state it (`hasAvatar`, `profileRevision`). The local account starts without
  one: `update_profile` takes the `avatar` argument (keep, remove or a base64 photo, refused with
  the backend's `profile_avatar_*` codes) and the snapshot follows. A concept-mockup world and
  an empty account hold none. Spaces keep their generated SVG icons (`fixtures/spaces.mjs`).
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
- **DM calls** (`fixtures/dm-calls.mjs`, driven by `dm-call-backend.mjs`): how
  each friend answers a call (`FRIEND_ANSWERS`: Aiko answers, Kenji declines,
  Elif is busy, Mert has no device online, Sofia rings until the 45 seconds
  are over), the four calls this device kept with Aiko, and the five
  `dm-call-*` worlds that start in a call or a ring.
- **Screen sharing** (`fixtures/screen-share.mjs`, driven by `screen-share-backend.mjs`; T13): who
  is live in which voice channel (Aiko, in the Lounge), the people who join this device's own share
  one after the other, privacy mode, a device that cannot capture, and the friend whose share a DM
  call carries, and a Mac's native capture, allowed or not. Only the seven `screen-share-*` worlds
  carry a script.
- **Message lab** (`fixtures/message-body.mjs`; test round 1, wave 4): only the `message-body` world
  has it. Tokyo Crew's `#message-lab` holds a message of every kind of text the message body
  draws, and Aiko's conversation is replaced by one with the same kinds (formatting, code, a quote,
  images, cards, a mention of the reader, replies). A message's Space invitation link picks its
  card's state with a marker in the link (see the link preview handlers below); replies point at an
  earlier message by index, or at one this device does not hold (`"missing"`).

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
its own. `dm-call-backend.mjs` answers the nine `dm_call_*` commands over one
call state they really change (`dm-call-changed`, `dm-call-incoming` and
`dm-call-ended` events; a hang-up answers with the call still up and ends it a
moment later, as the real call task does), moves a `dm-call-speaking` set on
the same tick while a call runs, and applies the one-call rule against
the voice channel (`scoped-voice.mjs` refuses a join while a call holds the
slot); from the console, `__HUB_PREVIEW__.backend.dmCall.ring("kenji")` rings
this device as that friend. `screen-share-backend.mjs` answers the sixteen `screen_share_*` commands
and the `screen-share-changed` event over one state they really change (T13; see below). `pairing-backend.mjs` mocks the joiner side of device pairing
(`start_device_pairing` and its two siblings) with a scripted session, since a
real pairing needs a second device.

### Wave 3: channels, reactions, pins, presence and typing (S37, S41, S42, S44, S45)

Mocked here to match master's backend (`backend-dto-contract.md`). Every
field is real, mutable state, never a hardcoded number a later read could
contradict.

**Folded into the existing DTOs.** `archived` (`ScopedSpaceSummaryDto`), `topic`/
`pinnedCount` (`ScopedChannelSummaryDto`) and `reactions`/`pinned`
(`ScopedMessageDto`) landed on the real bridge with master's wave B2, and
`syncing` with 0.0.1 test #75, so they are folded straight into
`scoped_list_spaces`, `scoped_space_channels`, `scoped_channel_messages` and
`scoped_search_messages` themselves. `scoped_list_spaces`'s `syncing` holds
the `syncing-space` scenario's three rows (every other scenario answers `[]`);
`scoped_retry_syncing_space({ spaceId })` marks one tried now and
`scoped_remove_syncing_space({ spaceId })` drops it, answering
`{ outcome: "pending" }` (the leave waits for a member, 0.0.1 test #185).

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
  fixture data and stays deterministic. With `channelId` it answers only the
  people in that voice channel, as a call's screens ask. `get_presence_settings()` /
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

For shorter read-latency screenshots, `capture.mjs --delay 4000 --settle 500` forwards
the existing preview `delay=` control. It waits for the preview's ready promise to be
installed before awaiting it. An unknown app-lock status renders a named opaque loading
cover in a separate portal, with private app children unmounted. That visible cover is
a valid loading surface; an unnamed or hidden cover and an otherwise empty root fail.

### Wave 3: invites and short codes (T41, T29f)

- `short-code-backend.mjs` answers `create_space_short_code({ spaceId,
  targetAccountId })`, `space_short_codes(spaceId)` and
  `revoke_space_short_code(code)` over the Space's real state. A code for one
  person makes a real invite in `space.invites` and is listed only while that
  invite stands (cancelling the invite forgets the code, as `scoped_cancel_invite`
  does in the backend); a join-link code is refused while the Space is
  invite-only; a Space holds at most 8 live codes (`space_codes_full`). A listed
  code names no person, as in the backend: the invite dialog kept who a code was
  for on the device (`personCodes.ts`), which "Invites you sent" still reads.
- `scoped_targeted_invites({ spaceId, cursor })` (T69, labelled in-memory
  preview) lists the invites this preview made in `space.invites`, one page with
  no cursor: a cancelled one is `revoked`, one whose person joined reads `used`,
  and nothing signed is invented. `scoped_cancel_invite` marks an invite
  cancelled (refusing a second cancel), so it stays listed.
- `dm-backend.mjs` answers `send_direct_message` like `send_packet` (deferred,
  receipt unverified, outbox pending). Mert and Sofia are the two friends it
  cannot reach: a message to them stays `retrying` in the activity list, which is
  how a queued invite reads; every other friend's message turns `received` a
  moment later.

### Wave 4: files in DMs and the shared-content panel (T29h, T23)

- `dm-files-backend.mjs` answers `pick_dm_attachments`, `discard_dm_attachment_selection`,
  `remove_dm_attachment_selection_file`, `dm_send_attachments`, `dm_fetch_attachment`,
  `dm_cancel_attachment_fetch`, `dm_export_attachment`, `dm_preview_attachment` and
  `dm_shared_content` over the conversations
  `dm-backend.mjs` keeps; a DM's files are records on the message (`fixtures/direct.mjs`'s
  optional fourth tuple element, made by `file()`), so a fetch, a send and the shared-content
  pages read and change the same state. A fetch takes about 1.6 s and fails with
  `dm_attachment_sender_unreachable` for Mert and Sofia (their devices are away) and with
  `dm_attachment_network_unavailable` in the `offline` scenario, and ends with
  `attachment_fetch_cancelled` when `dm_cancel_attachment_fetch` names it by the `fetchCancelId`
  its snapshot shows while it runs; a send takes about 1.2 s (the
  pending row's moment). A pick hands back canned files in turn (the third set holds an empty one
  and one over the limit, which the tray marks). Delivery ids are 32 hex characters, as on the
  wire. `get_conversation_page_around` answers the page that holds one DM.
- `dm-backend.mjs` also answers `send_dm_typing` (the signal goes nowhere) and
  `get_dm_history_sync_status` (nothing to pull). In the console,
  `preview_set_dm_typing({ peerAccountId, active })` makes a friend start or stop typing, and
  `preview_set_dm_history_sync({ peers: [{ cursor, head, syncing?, error? }] })` sets the history
  pulled from the account's other devices; both tell the app with the backend's own events.
- `scoped-shared-content.mjs` answers `scoped_shared_content` over a text channel's messages.
- Kenji's conversation holds files in all four states, images, a video and links (open it, then
  the header's "Shared media, files and links" button or Ctrl+Shift+F); Lina's holds 75 files, a
  long list to page through (a query reads at most 60 messages, so its pages come back short).
  Tokyo Crew's `#general` has three links in its messages next to its attachments.
- `scoped-link-preview.mjs` answers `scoped_preview_join` (a Space invitation's card),
  `fetch_link_image` (an embed's picture) and the opener plugin's `plugin:opener|open_url`, whose
  calls `preview_opened_urls` lists. No network is touched. A link's fate is read from a marker in
  its text: `OPEN` (the default), `MEMBER`, `EXPIRED`, `REVOKED`, `NOTFORYOU`, `INVALID`,
  `UNREACHABLE`, `FULL` (an open preview with 3,000 members, Join disabled), `FROMGRANT` (joiners
  hold only from their grant, so no history line), and `SLOW` (answers after two seconds); an image address answers a generated PNG,
  `wide` and `tall` change its shape, `slow` holds it, and `broken`, `toolarge`, `notimage` and
  `private` refuse with the backend's own `link_image_*` codes. The reply quotes of
  `scoped_channel_messages` and `get_conversation_page` are resolved from the target as it stands.
  `RACEFULL` starts below the cap, refuses redemption with `scoped_space_full`, and its one
  refreshed preview reads 3,000 members, exercising the terminal full state after a race.
  `RACEREMOTEFULL` exercises the cold joiner's generic remote refusal (`scoped_rejected`):
  only the one refreshed preview's 3,000-member count establishes the full state.
  `PENDINGFULL` first sends an approval request, then refuses Check approval as full;
  the one refreshed preview disables further checks in the pending dialog.
  `MEMBERFULL` is an already-member preview with 3,000 members; Open still opens the existing Space.

### Wave 5: saving files (T26, J)

- `save-file-backend.mjs` answers `save_logs` and `save_recovery_words` after 700 ms, the time a
  dialog takes: the path a user would have picked (`C:\Users\Deniz\Documents\...`). Nothing is
  written and no words are kept; `save_recovery_words` refuses what is not 12 or 24 words
  (`recovery_words_invalid`). `__HUB_PREVIEW__.backend.invoke("preview_cancel_next_save")` makes the
  next dialog cancel; a failure comes from the harness's own `failNext(command)`. The same module
  answers the three diagnostics Settings > About reads (`get_desktop_build_provenance`,
  `get_network_diagnostic`, `get_account_sync_diagnostic`) with a quiet, healthy device, and
  `get_app_health` (R-STORE-8) with nothing needing attention.
  `__HUB_PREVIEW__.backend.invoke("preview_set_app_health", { attention: ["store_degraded"] })`
  makes the next reads report a damaged table (also `storage_full`, `subsystem_stopped`); the
  shell's health notice shows on the next window focus, or within three minutes.

### Wave 5: the deadhand and the word filter (T44, T34b)

- `deadhand-backend.mjs` answers `deadhand_status`, `deadhand_set_panic`, `deadhand_set_duress`,
  `deadhand_set_inactivity` and `deadhand_panic`, the global-shortcut plugin's `register` and
  `unregister` and the window's `summon_main_window`, on top of `app-lock-backend.mjs`, and
  announces every change with `deadhand-changed` and a newer `seq`. It keeps the rules the
  settings show: a trigger needs an app password, a change needs the app unlocked and the password
  (a wrong one backs the next off), turning one on needs the recovery proof, the duress password
  cannot be the app password, and at the unlock prompt it wipes instead of unlocking.
- `scoped-word-filter.mjs` answers `scoped_word_filter`, `scoped_set_word_filter`,
  `scoped_held_messages`, `scoped_approve_message` and `scoped_check_outgoing_text` over one rule per
  Space that the commands really change, and changes what `scoped_send_message`,
  `scoped_edit_message` and `scoped_channel_messages` mean: a send the rule blocks is refused with
  `scoped_word_filter_blocked`, one it holds is sent with a `review` (seen by its author and by
  holders of `moderate_messages`, gone after the hold days), a masked word shows `***`. Setting the
  rule and the queue need `moderate_messages` (the local account has it in Tokyo Crew and Istanbul,
  not in Hub Dev). The built-in lists hold a few mild stand-in words (`darn`, `heck`, `lanet`).
  `__HUB_PREVIEW__.backend.invoke("preview_hold_message", { spaceId, channelId, authorAccountId,
  text, entries, createdAtMs })` makes another member's message arrive held.

### Wave 5: the recovery job (U1)

- `salvage-backend.mjs` answers `salvage_status`, `salvage_scan`, `salvage_import`,
  `salvage_skip`, `list_old_data`, `delete_old_data` and `recover_data_and_restart` over one
  mutable journal, so each screen state is a state the commands reach: the offer after a Recover
  data restart, the scan's categories with their counts and states, an import landing category by
  category, the completed summary, a failed job, the old-password prompt, a device without the
  account key, and Settings > Storage's old-data list with its due 30-day reminder. A scenario
  entry supplies its own `salvage` object (`scenarios/recovery.mjs`); `autoOffer` sets the
  one-start offer flag before the app mounts. `recover_data_and_restart` reloads into
  `recovery-offer` as the host restarts; the console's `__HUB_PREVIEW__.salvage` reaches the same
  backend.

### Wave 5: screen sharing (T13, SS5 and SS6)

- `screen-share-backend.mjs` answers `screen_share_settings`, `_set_help_relay`, `_state`,
  `_streamers`, `_arm_capture`, `_disarm_capture`, `_start`, `_update`, `_stop`, `_push_frame`,
  `_watch`, `_unwatch`, `_watch_video`, `_request_keyframe`, `_report_decoder` and `_ack_frames`,
  and announces every change with `screen-share-changed` and, for the channel a device went live
  or stopped in, an `app-state-changed` invalidation (so the LIVE badges follow). It keeps the
  rules the UI shows: a watch or a share needs a call, a watch right after a join is refused with
  `screen_share_sharer_unreachable` until the voice links are up, a device cannot watch itself or
  watch the same sharer twice, one share at a time, a share and a watch end `call_left` once the
  device leaves their call, and privacy mode feeds fewer viewers directly.
- A share answers its number and the targets to encode at, then the scripted viewers join one after
  the other (Aiko after 0.9 s, the next 1.4 s later each); pushed frames are accepted and dropped.
  A watch answers the stream's info, then plays a looped clip of a made-up desktop as real VP8 frames
  through the real decode worker.
- The page half (`screen-share-page.mjs`, installed by `install-preview.mjs`) fakes what a browser
  tab lacks: `getDisplayMedia` answers a canvas stream of the made-up desktop (a window of it for
  the Window card), and `__HUB_SCREEN_SHARE_FEED__` encodes the clip with the page's own
  `VideoEncoder`. `screen_share_*` commands answer at once, without the world's read delay.
- From the console: `__HUB_PREVIEW__.backend.screenShare` has `endStream("aiko")` and
  `startStream("aiko")` (her stream stops or comes back), `sharerNotice("slow_upload" |
  "relay_budget")`, `viewerNotice("reconnecting" | "catching_up")` and `endWatch(reason)`.
- Catalogue ids: `screen-share-channel-list`, `-stage`, `-watching`, `-go-live`, `-live`,
  `-privacy`, `-unsupported`, `-dm` and `-dm-watching`; their steps click the same controls a person
  does, addressed by catalog key, so `--locale tr` works.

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
and 1024x700. A case fails (exit 1) on an uncaught page error or an empty
`#root`.

Options: `--scenario a,b|package:P5|all` (a committed world, a catalogue id,
every catalogue id a package's `scenarios/*.mjs` module owns, or everything),
`--route a,b` (route keys from `--list`, for a bare-world scenario only --
a catalogue id already carries its own route), `--look a,b|all` (or its
alias `--theme`), `--locale en,tr`, `--scale 1,1.25`, `--out <dir>` (under
`e2e/preview/out/`, default `manual`), `--viewport 1280x800`,
`--scheme dark,light`, `--browser edge|chromium|webkit`, `--settle <ms>` (wait
before each shot, 1500 by default), `--list`, and the accessibility flags of
section 6.5: `--keyboard` (walks Tab stops, shoots each, fails on a missing
accessible name or focus ring), `--forced-colors`, `--reduced-motion`,
`--material solid`, `--zoom <n>`, `--browser-keys` (presses Hub's
accelerators), `--layout-shift`.

Layout reports (UI polish pass, 2026-10-22): `--overflow-report` lists text
wider than its box; `--wrap-report` (`wrap-rules.mjs`) lists one-line parts
(buttons, tabs, menu items, segments, chips, badges, titles, labels, names,
or anything marked `data-single-line`) that lay out on more than one line, a
setting row whose control sits under its label at 360 px or wider, and cut
text with neither a tooltip nor a full accessible name. Descriptions,
paragraphs, toasts and `data-multiline` parts may wrap. `--placeholder-report`
lists empty fields whose placeholder wraps, breaks inside a word or is
clipped without an ellipsis (`placeholder-report.txt`). Any of these reports writes
`layout-defects.jsonl` and one deduplicated `defect-list.txt` by component
and part; the wrap report also lists, for review only, the cut text a tooltip
covers (`cut-covered.txt`), `--flex-wrap-report` the wrapping flex rows
that did wrap (`flex-wrap-list.txt`) and `--target-report` the controls under
the phone's 44 px hit target (`target-list.txt`), all three also in
`layout-notes.jsonl`. `--resize-viewports` loads each page once and resizes it
through `--viewport`'s list; `--no-screenshots` measures without shooting.
`node e2e/preview/defect-list.mjs <dir>... [--notes kind] [--out file]` merges
several runs into one list (with `--notes`, the review notes of that kind).
`node --test e2e/preview/wrap-rules.test.mjs` checks the rules' pure parts.

## WebKit smoke

```powershell
cd apps/desktop
npx playwright-core install webkit
npm run test:webkit
```

macOS WKWebView and Linux WebKitGTK are WebKit, while the unit tests run in
Node and every other harness here on Chromium or WebView2. `test:webkit` runs
capture.mjs with `--browser webkit` (Playwright's WebKit build, installed once
by the first command) on onboarding and the `default` world's home in all nine
looks, into `out/webkit/`. WebKit ships without `requestIdleCallback`: an
unguarded call once threw in the root effect, React unmounted the whole tree
and the first macOS build opened a black window. Append `-- --port <n>` to use
another preview port.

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

## Experience loading verification

Normal startup loads the common foundation, shared completion and one experience stylesheet.
`experienceStyles.ts` resolves Vite URL assets and awaits stylesheet load; `packRegistry` also
awaits the layout/decor JS. The old look stays applied until both are ready. Pack styles are
inserted before shared completion to preserve specificity and source order. Successful resources
stay cached; a failed stylesheet is removed and can be requested again. Optional art/accent
preparation keeps its own timeout, separate from essential readiness.

Picker SVG colours come from the small scoped `tokens/previews.css`; displaying cards does not
load all six skins. Regenerate/check colours with existing Node:

```powershell
node scripts/generate-preview-tokens.mjs --check
node e2e/preview/lazy-preview.mjs --port 5174 --part all
node e2e/preview/lazy-retry.mjs --port 5174
node e2e/preview/lazy-build-metrics.mjs .ui-local/lazy-after-final after-build-final
```

The main loading proof covers nine cold starts, all 81 origin/target pairs, both pickers and real
CSS delay/abort/retry. It records screenshots, every-frame CSS/decor readiness, saved preference
stability, resource URLs, CSSOM size/rules and cold/warm timings. The focused retry proof covers
all nine looks in EN/TR and ensures the old load-error toast closes while another toast remains.
Reports live under `out/lazy-2026-10-07/`. Build metrics distinguish static entry bytes from the
completion/active CSS that startup also needs; static CSS alone is not the startup total.

## Current UI quality

The owner's 2026-10-07 follow-up allows the current feature set to evolve beyond the original
concept coordinates. `fidelity.mjs` now defaults to a current-product quality gate. It measures
visible required surfaces, a single stage column, working control hit targets, viewport bounds,
role-specific type floors, text contrast, reading backings, physical paint ownership, rounded
clipping and settings save stability. It does not generate a baseline from the app itself.

```powershell
node e2e/preview/fidelity.mjs --experience all --look all --state all --port 5174 --out quality
node --test e2e/preview/quality-rules.test.mjs
node e2e/preview/quality-mutation.mjs 5174
```

The full gate covers nine looks, EN/TR and 1440x900/1060x720 across chat, voice, messages, Home,
Contribution settings and empty Spaces: 216 cases. Use `--locale en,tr` and `--viewport
1440x900,1060x720` to select contexts. Each case saves a screenshot and measured JSON; `report.md`
and `report.json` summarize coverage and failures. Exit 0 means all selected checks pass; exit 1
means a quality failure, and exit 2 means a runner error. Inspect screenshots as well: automated
geometry and sampled solid-surface contrast cannot judge every image, font or UX decision.

`quality-mutation.mjs` temporarily replays five repaired defects in isolated browser pages and
requires rejection, then a clean pass after restoration. It does not edit application files.

## Historical concept diagnostics

The owner explicitly requested a reference refresh on 2026-10-07, after allowing the current
feature set to grow beyond the original concepts. Reviewed current references live in
`docs/design/references/ui-2026-10-07/`: nine looks × chat/voice, EN, 1440x900, scale 1.
Each reference has a PNG and static geometry/type/paint JSON; its manifest records source,
review and repeat proof. Speaking state, clock values and world pixels are outside this static
comparison. Dynamic voice tile height is excluded; tile position/width and avatar/name anatomy
remain measured. Validation also runs the quality checks and never creates missing references.

```powershell
node e2e/preview/fidelity.mjs --mode reference --experience all --look all --state all --port 5174
```

Reference mode checks geometry within 1px and exact computed type, colour, border and radius.
It defaults to the canonical reference context; use quality mode for EN/TR and compact checks.
Refreshing references is a separate explicit command, `refresh-reference.mjs --refresh`;
capture alone cannot mark them reviewed. The original HTML mockups, mappings and pixel
thresholds remain unchanged in the historical mode below.

```powershell
node e2e/preview/fidelity.mjs --mode concept --experience sky --state chat --port 1430
```

Measures how far a screen is from its approved concept
(`docs/design/mockups/<exp>/index.html`). The original mappings and strict thresholds remain
available for diagnostics; they are not the current-product quality acceptance gate. One run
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
`src/dev/previewLinkPreview.test.ts` runs the link preview answers through the real
`linkPreviewBridge` parsers (and the opener plugin's own call) and checks the message lab's replies.
`src/dev/previewScreenShare.test.ts` runs the screen share answers, events and frames through the
real `screenShareBridge` parsers and `readFrameMessage`, and checks the rules above (a call and a
link to the sharer, not oneself, not twice, `call_left`, the stream that ends, privacy mode).
