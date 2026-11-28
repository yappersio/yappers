# server-vote

`/vote question | option | option` posts the `poll.xdc` Yapp. The bot owns the
question and counts: a member's vote is a request, and only the bot's
authoritative `poll` update changes the card. It closes on the duration (or
`duration_s`), posts an embed with the counts, and the **Show details** button
answers through `onComponent` with an ephemeral result for the caller.

With the `native` option (`/vote ... --native`) it posts a native `send_poll`
instead; its counts stay on the native poll card and the result card says so.

Run its fake-server test with `node --test` in this folder.
