# Bots end-to-end scenario

Two ways to run it. Both need `node` 18+ on PATH (the bots' runtime).

## 1. Swarm coverage rank 77 (`--coverage bots-e2e`)

The swarm hosts the two member devices (the fixture's owner and member) and runs `chess-bot`
and `spacecoin` under `yappers-server`'s headless runtime in one Space:

1. `/chess <member>`, both sides taken, `e2e4` and `e7e5` (checked in the bot's kv).
2. MCP on for chess-bot; the owner presses **Allow AI** on the consent card; the member writes
   "@chess-bot open a chess game for me and @owner"; an MCP client on the bot's real rmcp
   server (stdio transport) lists `run_command`, reads the message and runs `/chess <owner>`:
   a game starts with the member as invoker; a second run answers `already_ran`.
3. Spacecoin held by the bot: `/coin start`; card claim (10), second claim `cooldown`; the
   owner claims; a card transfer of 4 by the owner's 12-character wallet code (asked: the
   owner's name and code, then confirmed) and `/coin transfer @owner 3` (answered to the member
   alone); purchase refused `insufficient`; a member's `/coinadmin grant` dropped by the host;
   the owner's grant 100; card purchase of 2 elma (53 coins, 2 elma); the owner's own `info`
   says 17; no update carries a balance, an account id, an address or a name.
4. Spacecoin held by a person (no bot): the owner posts the Yapp; the holder's first pass
   announces the key requests are sealed to; the member's claim waits (no answer) until the
   holder's next pass; then it answers 10; a second claim answers `cooldown`; a purchase
   answers `insufficient`; the owner claims and grants 100 with its own request updates; the
   member buys 2 elma and pays the owner 7 in one pass (53 / 2 elma); the member's forged answer
   is ignored; no update carries a balance, and every request is an id, a key and ciphertext of
   one size. Requests and the holder are `spacecoin-cli.mjs` (the Yapp's own `host.js` under
   node, a key file per device, a ledger file for the holder) over each device's update log.

```sh
cargo build --release -p yappers-swarm
target/release/yappers-swarm --coverage bots-e2e --network public
```

Like rank 69 it needs `--network public`. Timeout 30 minutes; the run log has one
`coverage_bots_e2e` line with what each step saw.

## 2. By hand on a running `yappers-server` with two real member devices

Member A owns Space S (channel C), member B is in it. On the server:

```sh
yappers-server run                                   # the daemon; keep it running
yappers-server bot create chess-bot
yappers-server bot create spacecoin
yappers-server bot script set chess-bot --from bots/examples/chess-bot --yes
yappers-server bot script set spacecoin --from bots/examples/spacecoin --yes
yappers-server bot join chess-bot <join link of S> --standard
yappers-server bot join spacecoin <join link of S> --standard
yappers-server bot mcp enable chess-bot              # prints ymcp_... once
yappers-server bot ai consent chess-bot <S id> --channel <C id>
```

A presses **Allow AI** on the card. Then:

- A: `/chess <B's account id>`; A and B take sides in the card and play two moves.
- B: "@chess-bot open a chess game for me and @A" (mention both). Then on the server:

  ```sh
  export YAPPERS_MCP_TOKEN=ymcp_...                   # never on the command line
  node bots/examples/spacecoin/e2e/mcp-run-command.mjs \
    --url http://127.0.0.1:8765/bots/chess-bot/mcp \
    --space <S id> --channel <C id> --match "open a chess game" \
    --command "/chess <A's account id>"                # expect: status sent, invoker = B
  # the same again with --expect already_ran
  ```

  The command's arguments must be the member's own: every word after `/chess` appears in B's
  message or is a member B mentioned (`/chess <someone B did not mention>` is refused).

- A: `/coin start`. B: Claim in the card (+10), Claim again (wait shown), Send 4 to A's code
  (shown in A's card) and Confirm,
  `/coin transfer @A 3`, Buy elma (Not enough coins), `/coinadmin grant @B 1000` (no answer:
  the host drops it). A: `/coinadmin grant @B 100`. B: Buy 2 elma: 53 coins, 2 elma on both devices.
- Person-held: A posts `bots/examples/spacecoin/spacecoin.xdc` from the composer and keeps it
  open; B claims, buys and sends to A's code from the card and sees only B's own coins; with
  A's card closed, B sees "Waiting for the host" until A opens it again. A's other device says
  "Open Spacecoin on the device that posted it"; A exports the ledger and imports it there to
  move it.
