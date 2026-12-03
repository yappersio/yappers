# spacecoin

A coin ledger for a Space. Members claim coins every few minutes, buy **elma** (apples) in the
shop and pay each other; admins grant, reset and set the price and the cooldown. The Spacecoin
Yapp (`yapp/`, packed into `spacecoin.xdc`) works two ways, with one set of rules
(`yapp/ledger.js`, used by both referees the way `chess-rules.mjs` is shared by chess-bot):

## (a) Under this bot

`/coin start` posts the card. The bot is the deployer and the only authority:

- The ledger lives in the bot's kv, per Space: `sc:<space>` (config, admin roles, the card,
  feed, recent accounts) and `sc:<space>:a:<account>` (balance, elma, last claim, the member's
  card address and name). Nothing published carries an account id.
- The card reaches the bot through declared Yapp methods: `info`, `claim`, `buy`
  (`{item, n}`), `transfer` (`{to: card address, amount}`). A refusal is an answer the card shows
  (`cooldown` with `wait_ms`, `insufficient`, ...). The 5-minute cooldown is the server's clock.
- Commands hit the same ledger: `/coin balance [@user]`, `/coin claim`,
  `/coin transfer @user <amount>`, `/coin buy elma [n]`, and for the Space owner, an Admin or a
  Spacecoin admin role: `/coin grant @user <amount>`, `/coin reset @user`,
  `/coin price elma <n>`, `/coin cooldown <minutes>`, `/coin role <role id>` (toggles a role).
  The bot reads the invoker's standing with `get_member`. A user is a 64-hex account id (an `@`
  in front is fine).
- Every change takes the Space's lock and its accounts' locks (sorted, so concurrent calls never
  double-spend), saves, then republishes the card's `state` (`authority: "bot"`), so open cards
  update live. A restart resumes from kv and declares every card's methods again.

## (b) Deployed by a person (no bot)

Anyone can post `spacecoin.xdc` from the composer. The person who posts it is the host: their
own device holds the ledger and their own page is the authority (`yapp/host.js`). It stays a
normal mode-0 Yapp:

- Members' claim, buy and transfer (and admins' actions) are request updates. The deployer's
  page (its `webxdc.selfAddr` equals the host-verified `webxdc.yappers.deployer`) applies them in
  the order its device stored them, with the same rules, at its own clock, and publishes the
  whole ledger as one `state` update (`authority: "page"`, at most 60 accounts so it stays one
  16 KB update). Every page renders only the deployer's state; a member's state update is
  ignored.
- Each member's row keeps the sequence of their last applied request, so a reopened page
  never applies a request twice. One request per member and kind is applied per pass (later
  ones are skipped) and a page sends one at a time per kind, so members cannot flood the host.
- While the host is away, requests wait in the log and members see "Waiting for the host";
  they are applied when the host opens the Yapp again (a queued claim is judged then).
- The deployer is admin and can name other admins (a setting only the deployer's state
  carries).

The page finds its mode from what it can see: it is the host when its address is the
deployer's; otherwise the deployer's latest state says `bot` or `page`; before any state it asks
`webxdc.host.call("info")`: a Spacecoin bot answers, anything else refuses `unknown_method`.
Bot commands exist only in mode (a).

This person-hosted mode is the 0.0.2 stand-in for the host and ledger Yapp modes of 0.0.3. It
uses only mode 0 and plain webxdc updates, so it keeps working unchanged when those modes
arrive.

## Files and tests

- `spacecoin-bot.mjs`: the bot; `yapp/`: the Yapp's source; `node build-yapp.mjs` packs
  `spacecoin.xdc` deterministically (a test checks the committed file matches).
- `node --test` in this folder runs the page-host tests (`page-host.test.mjs`: ordering,
  cooldown, double spend, an offline host's queue, admins, size), the bot tests against a fake
  server (`spacecoin-bot.test.mjs`) and the end-to-end helpers' tests.
- `e2e/`: helpers for the real-network scenario (swarm coverage rank 77, see
  `e2e/README.md`): `page-host-pass.mjs` runs one host pass over a device's update log, and
  `mcp-run-command.mjs` is a small MCP client over HTTP for `run_command`.
