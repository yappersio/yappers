# xox-bot

`/xox [@user]` posts `xox-arena.xdc`. The bot is the referee and the other
player: it assigns seats from the players' per-instance keyed `sender_addr`
(the page's `webxdc.selfAddr`), accepts a move only from the player whose turn
it is and only on an empty cell of the current round, then sends the
authoritative board update. Raw account ids stay private in its kv store; a
member's crafted `board` update is ignored, and the Yapp also accepts only the
deployer's board. A restart resumes the board from kv.

The bot plays as O after every X move: it finishes a line, blocks one, then
takes the centre, a corner and a side. Challenge a member with the `opponent`
option to let two people play with the bot refereeing.

Run its fake-server test with `node --test` in this folder.
