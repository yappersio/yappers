# spacecoin

A coin ledger for a Space. Members claim coins every few minutes, buy **elma** (apples) in the
shop and pay each other; admins grant, reset and set the price and the cooldown.

Spacecoin works like an API: **one holder keeps the ledger; everyone else asks and gets
answers about themselves only.** No update ever carries the ledger or anyone's balance, so
there is no member cap and no 16 KB problem. The Spacecoin Yapp (`yapp/`, packed into
`spacecoin.xdc`) works with two holders and one set of rules (`yapp/ledger.js`, used by both the
way `chess-rules.mjs` is shared by chess-bot):

## (a) Held by this bot

`/coin start` posts the card; the bot is the deployer and the holder.

- The ledger lives in the bot's kv, per Space: `sc:<space>` (config, the card, a few recent
  lines, seq), `sc:<space>:a:<account>` (balance, elma, last claim, the member's card address
  and name) and `sc:<space>:w:<instance>:<addr>` (which account a card address is). A change of
  two accounts (a transfer) is first written as one journal record (`scj:<space>`); a restart
  finishes a journal it finds. Every change takes the Space's lock and its accounts' locks
  (sorted, so concurrent calls never double-spend).
- The card calls the bot's declared methods and the bot answers the caller alone: `info` (its
  own balance, elma, cooldown and the prices), `claim`, `buy` (`{item, n}`), `transfer`
  (`{to: wallet code, amount}`: answers the recipient's current name, the amount and a token,
  nothing moves yet) and `confirm` (`{token}`: the transfer happens; once, by the asker only).
  A wallet code is the first 8 characters of a member's card address; each card shows the
  member's own. A refusal is an answer too (`cooldown` with `wait_ms`, `insufficient`, ...). The
  5-minute cooldown is the server's clock.
- The card's own update is small and fixed in size: the prices, the cooldown and at most 8
  recent lines (who claimed, bought or paid, and how much). Never a balance or a member table.
- Commands hit the same ledger. `/coin start | balance [@user] | claim | transfer @user
  <amount> | buy elma [n]` is for everyone. `/coinadmin grant @user <amount> | reset @user |
  price elma <n> | cooldown <minutes> | start` is registered `admin` and `destructive`: the host
  lets only the Space owner or an Admin type it, and the bot's AI agent never runs it (the bot
  checks the standing again with `get_member`). A user is a 64-hex account id (an `@` in front
  is fine) or, typed by a member, a mention.
- A `/coin transfer` or `/coin buy` the bot's AI agent ran for a member (`via: "ai"`) moves
  nothing: the bot posts a card naming the amount and the recipient's current display name
  (a recipient who is not a member gets no card), with Confirm and Cancel that only that member
  can press, once, within 10 minutes (a newer request replaces an older card; two presses at
  once decide once; expired cards are swept at a restart). Such a command takes account ids
  only, never a mention of the asking message.
- A restart resumes from kv, sweeps expired confirmations and declares every card's methods again.

## (b) Held by the person who posted it (no bot)

Anyone can post `spacecoin.xdc` from the composer. One device of the person who posts it holds
the ledger (`yapp/host.js`); it stays a normal mode-0 Yapp.

- The ledger lives only in the holding device's own storage. The deployer can **export** it to
  a file (to keep a copy, or to move it) and **import** it on another device.
- Members, and the deployer too, send request updates: an id, the action and the asking
  device's public key. The holder applies them with the same rules, in the order its device
  stored them, at its own clock, at most 32 a pass, and answers each with an entry **sealed to
  the asking device** (ECDH P-256 + AES-GCM): that member's own balance, elma, cooldown and
  result. Other members see an id, an address and ciphertext. Answers ride `res` updates of at
  most 15,000 bytes, many to an update.
- A request is applied once: the ledger keeps the last storage serial the holder processed,
  saved with the ledger before the answers go out (they wait in an outbox until sent), and a
  request whose id already has an answer in the log is never applied again (after an import on
  another device too).
- Only the device that holds the ledger hosts. It announces itself (`host`: its key and a
  number); the best announcement (highest number, then lowest key) is the holder. The
  deployer's other devices show "Open Spacecoin on the device that posted it". Importing a file
  announces a higher number, so the importing device takes over and the old one stops.
- **A holder that lost its storage cannot rebuild the balances** from the answers (they are
  sealed to members): restore an exported file. Export often if the card matters.
- While no holding device is open, requests wait in the log and members see "Waiting for the
  host"; they are answered when the holder opens the Yapp again (a queued claim is judged then).
- The deployer is admin and can name other admins by wallet code.

The page finds its holder from what it can see: it is a deployer device when its address is the
deployer's; a bot's card update says a bot holds it; before any, it asks
`webxdc.host.call("info")`: a Spacecoin bot answers, anything else refuses `unknown_method`.
Bot commands exist only in mode (a).

This person-held mode is the 0.0.2 stand-in for the host and ledger Yapp modes of 0.0.3. It
uses only mode 0 and plain webxdc updates, so it keeps working unchanged when those modes
arrive.

## Files and tests

- `spacecoin-bot.mjs`: the bot; `yapp/`: the Yapp's source; `node build-yapp.mjs` packs
  `spacecoin.xdc` deterministically (a test checks the committed file matches).
- `node --test` in this folder runs the holder tests (`page-host.test.mjs`: sealed answers,
  cooldown, 500 members under the update limit, double spend, restart from storage, export and
  import, one holder), the bot tests against a fake
  server (`spacecoin-bot.test.mjs`) and the end-to-end helpers' tests.
- `e2e/`: helpers for the real-network scenario (swarm coverage rank 77, see
  `e2e/README.md`): `spacecoin-cli.mjs` plays the holder (over a ledger file) and a member (with its own key)
  over a device's update log, and
  `mcp-run-command.mjs` is a small MCP client over HTTP for `run_command`.
