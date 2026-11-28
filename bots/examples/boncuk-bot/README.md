# boncuk-bot

`/boncuk` posts the `boncuk.xdc` Yapp from this package. The bot keeps the
ledger in its key-value store: each verified claim from a member adds one bead,
with a 15-second cooldown per account and deduplication by update serial and
claim id. After every claim it sends the authoritative `ledger` update.

The Yapp's **Show my balance** button calls `webxdc.host.call("balance", {})`.
The bot declares that method with a closed empty params schema and answers with
`interaction.sender`'s own balance; an extra `account` param is refused
`invalid_params`, so a member cannot ask for anyone else's balance.

Run its fake-server test with `node --test` in this folder.
