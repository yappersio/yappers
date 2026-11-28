# xox-bot

`/xox [@user]` posts `xox-arena.xdc`. The bot is the referee and the other
player: it assigns seats, accepts a move only from the player whose turn it is
and only on an empty cell of the current round, then sends the authoritative
board update. A member's crafted `board` update is ignored; the Yapp also
accepts only the deployer's board.

The bot plays as O after every X move: it finishes a line, blocks one, then
takes the centre, a corner and a side. Challenge a member with the `opponent`
option to let two people play with the bot refereeing.

Run its fake-server test with `node --test` in this folder.
