# Sample mini apps

Two small apps for the first catalog, both usable in any standard webxdc host and as the host
lane's fixtures for `webxdc.yappers`:

- `checklist/` — a shared list. Every update is an operation (`add`, `check`, `remove`), so peers
  that receive the operations in different orders converge. A remove before its add stays a
  tombstone, and a check before its add is kept.
- `tictactoe/` — two-player tic-tac-toe. Joins, moves and rematch votes are operations; the
  verified sender and the author's sequence order them, and the first move pins the two-player
  roster, so delivery order cannot fork the game. A spectator's move is never played, and a
  wrong-turn or off-chain move is skipped instead of freezing the game. The sample is not an
  anti-cheat system: a modified client controls its own updates.

Every file carries an MIT header; each app has the full `LICENSE`. There is no build step, no
network request, no external font and no framework. The UI is English or Turkish from
`navigator.language`, follows `prefers-color-scheme`, and has keyboard focus styles, labels and an
`aria-live` status.

## Host metadata

The apps use the standard `window.webxdc` API. When a Yappers host delivered the update, they read
the host-verified `update.yappers.sender.addr` and `update.yappers.sequence`; the sender's display
name comes from the payload and is only shown next to the verified address. In a standard host
without `yappers`, they fall back to the payload's `by`/`byName` plus `webxdc.selfName`. A
non-Yappers host therefore still works; it just cannot prove the sender. Tictactoe orders joins
by verified sender and author sequence, never the payload's `at`, and the first move names the two
joins it plays with; a join that arrives later is a spectator.

The apps also honor the Yappers `webxdc.yappers.canWrite` flag: a read-only member gets a read-only
list or board.

## Realtime in a Yappers host

`webxdc.joinRealtimeChannel()` returns the standard channel (`send`, `setListener`, `leave`), plus
`joined`: a promise that resolves once the channel is live and rejects with an `Error` named
`RealtimeRefused` whose `reason` is one of:

- `"unsupported"`: the app runs in a group text channel; only DMs and app rooms have a live
  session in Yappers 0.0.2;
- `"busy"`: this device is in a voice or DM call;
- `"full"`: the app room's live session is at its capacity;
- `"unavailable"`: no network, a locked chat, or the app was closed.

A refused channel is left; the app may call `joinRealtimeChannel()` again later. A standard host has
no `joined`, so check for it before awaiting:

```js
const channel = webxdc.joinRealtimeChannel();
channel.joined?.catch((error) => showOffline(error.reason));
```

The persistent state (`sendUpdate`) keeps working whatever the realtime answer is.

## Preview and pack

Open an app through the included static server (ES modules do not load from `file://`):

```sh
node tools/webxdc-samples/preview.mjs
# http://127.0.0.1:4173/checklist/
```

Without `window.webxdc` the app shows a preview banner and seeded content; it never pretends to be a
live room.

Build an `.xdc` (deterministic ZIP with `manifest.toml` and `icon.png`):

```sh
node tools/webxdc-samples/pack.mjs apps/webxdc-samples/checklist
# apps/webxdc-samples/dist/checklist.xdc
```

Regenerate the two icons with `node tools/webxdc-samples/make-icons.mjs`.

## Tests

```sh
node --test apps/webxdc-samples/test/checklist.test.mjs apps/webxdc-samples/test/tictactoe.test.mjs tools/webxdc-samples/pack.test.mjs
```

The convergence tests drive each app's update engine through a fake two-peer host
(`test/host.mjs`) and apply the same operations in opposite orders. The pack test inflates every
entry back and checks the bytes.
