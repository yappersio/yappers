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

- The ledger lives in the bot's kv, per Space. A kv key is at most 128 bytes, so `<s>` is the
  first 24 hex characters of the Space id and `<inst>` the first 16 of the card instance:
  `sc:<s>` (config, the card, a few recent lines, seq), `sc:<s>:a:<account>` (balance, elma,
  last claim, the member's card address and name) and `sc:<s>:w:<inst>:<addr>` (which account a
  card address is). A change of two accounts (a transfer) is first written as one journal
  record (`scj:<s>`); a restart
  finishes a journal it finds. Every change takes the Space's lock and its accounts' locks
  (sorted, so concurrent calls never double-spend).
- The card calls the bot's declared methods and the bot answers the caller alone: `info` (its
  own balance, elma, cooldown and the prices), `claim`, `buy` (`{item, n}`), `transfer`
  (`{to: wallet code, amount}`: answers the recipient's current name, their wallet code, the
  amount and a token, nothing moves yet) and `confirm` (`{token}`: the transfer happens; once,
  by the asker only, and only a token this card's `transfer` made in this Space). `buy` takes
  `max_cost` too: the most the member agreed to pay (the card sends the price it showed); a
  higher price refuses `price_changed`. A wallet code is the first 12 hex characters of a
  member's card address; each card shows the member's own. A refusal is an answer too
  (`cooldown` with `wait_ms`, `insufficient`, ...). The 5-minute cooldown is the server's clock.
- The card's own update is small and fixed in size: the prices, the cooldown and at most 8
  recent anonymous lines (a claim, a purchase or a payment and how much: no address, name or
  account). Never a balance or a member table.
- Commands hit the same ledger, and their answers go to the invoker alone (`ephemeral`: the
  server delivers them as a DM). `/coin start | balance | claim | transfer @user <amount> | buy
  elma [n]` is for everyone; `balance` is one's own only (nobody can ask for another member's).
  `/coinadmin grant @user <amount> | reset @user | price elma <n> | cooldown <minutes> | start` is
  registered `admin` and `destructive`: the host lets only the Space owner or an Admin type it,
  and the bot's AI agent never runs it (the bot checks the standing again with `get_member`). A
  user is a 64-hex account id (an `@` in front is fine) or, typed by a member, a mention.
- A `/coin transfer` or `/coin buy` the bot's AI agent ran for a member (`via: "ai"`) moves
  nothing: the bot posts a card naming the amount and the recipient's current display name and
  account handle (`@` and the first 12 characters of the account id; a recipient who is not a
  member gets no card), or the purchase and its cost now (a higher price at the press refuses),
  with Confirm and Cancel that only that member can press, once, within 10 minutes. Such a
  command takes account ids only, never a mention of the asking message; the host already
  refused any argument the member did not write or mention.
- A member has at most one waiting confirmation (`scpi:<s>:<account>` names it), the AI's
  card or the card's transfer alike: a newer one replaces the older, and every new one first
  sweeps the expired ones. Two presses at once decide once; a card's token is confirmed only by
  the card, a button's only by the button.
- A restart resumes from kv, sweeps expired confirmations and declares every card's methods again.

## (b) Held by the person who posted it (no bot)

Anyone can post `spacecoin.xdc` from the composer. One device of the person who posts it holds
the ledger (`yapp/host.js`); it stays a normal mode-0 Yapp.

- The ledger lives only in the holding device's own storage. The deployer can **export** it to
  a file (to keep a copy, or to move it) and **import** it on another device.
- Only the device that holds the ledger hosts. It announces itself (`host`: its key, a number
  and the ledger's P-256 public key); the best announcement (highest number, then lowest key)
  is the holder. The deployer's other devices show "Open Spacecoin on the device that posted
  it". Importing a file announces a higher number, so the importing device takes over and the
  old one stops.
- Members, and the deployer too, send request updates: an id, the asking device's public key
  and the request body (the action, its amount, recipient and price, the member's name)
  **sealed to the holder's key** (ECDH P-256 + AES-GCM). A member can send once a holder has
  announced itself. The holder applies them with the same rules, in the order its device stored
  them, at its own clock, at most 32 a pass and at most 4 of one sender (round-robin across
  senders, so one member's flood never holds the others back), and answers each with an entry
  **sealed to the asking device**: that member's own balance, elma, cooldown and result.
  Requests and answers are padded to fixed size buckets before sealing, so other members see
  who asked and when, never what: an id, an address and ciphertext of one size. Answers ride
  `res` updates of at most 15,000 bytes, many to an update. A purchase carries the price the
  member saw (`max_cost`); a higher price refuses it.
- A request is applied once. The ledger keeps, per sender, the ids it applied, and the outbox of
  answers not yet sent (saved before the answers go out). A failed publish keeps the outbox and
  retries after a back-off (1 s, doubling, at most a minute); no new request is applied until
  it went out. Passes run one at a time. `last_serial` (everything at or below it is done on
  this device) lets the holder drop finished requests from memory.
- The deployer can **export** the ledger to a file (balances, applied ids, outbox and the
  holder's private key: keep it private) and **import** it on any device. Importing reloads the
  card and reads the log again: the waiting answers go out, the applied ids are skipped and
  every other logged request is applied in order. Restoring an older file therefore replays
  the requests after it instead of rolling them back (a claim is judged at the new clock). The
  file grows by about 25 bytes per request applied.
- **A holder that lost its storage cannot rebuild the balances** from the answers (they are
  sealed to members): restore an exported file. Export often if the card matters.
- While no holding device is open, requests wait in the log and members see "Waiting for the
  host"; they are answered when the holder opens the Yapp again (a queued claim is judged then).
- The deployer is admin and can name other admins by wallet code. An answer about another
  member (a transfer, a grant) names them by name and wallet code.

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
