# server-vote

`/vote question | option | option` posts the `poll.xdc` Yapp. The bot owns the
question and counts: a ballot is the private host call
`webxdc.host.call("vote", {option})`, never a public update, so other members
see only counts (the bot operator sees the sealed ballots). A member may
change the one ballot until the close; a ballot after `closes_at` is refused.
Counts are published at most once every 10 seconds while the poll is open, so
a burst of ballots does not spam the card; closing publishes the final counts
immediately. The bot closes on the duration (or `duration_s`), posts an embed
with the counts, and the **Show details** button answers through `onComponent` with an
ephemeral result for the caller. Per-member ballots and vote keys are separate
kv values, so a large poll never grows one value past 64 KiB.

With the `native` option (`/vote ... --native`) it posts a native `send_poll`
instead; its counts stay on the native poll card and the result card says so.

Run its fake-server test with `node --test` in this folder.
