# boncuk-bot

`/boncuk` posts the `boncuk.xdc` Yapp from this package. The bot keeps the
ledger in its key-value store: each verified claim from a member adds one bead,
with a 15-second cooldown per account and deduplication by update serial and a
bounded claim-id set. A member's balance and cooldown are their own kv key and
the game record keeps only totals and at most 32 claim ids, so a thousand
claimers never grow one value past 64 KiB. After every claim it sends the
authoritative `ledger` update with totals only; no account id or prefix is
published. A restart scans the kv store and resumes every game.

The Yapp's **Show my balance** button calls `webxdc.host.call("balance", {})`.
The bot declares that method with a closed empty params schema and answers with
`interaction.sender`'s own balance; an extra `account` param is refused
`invalid_params`, so a member cannot ask for anyone else's balance.

Run its fake-server test with `node --test` in this folder.
