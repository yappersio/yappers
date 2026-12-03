# chess-bot

`/chess [@user]` posts `chess.xdc`, the official Chess Yapp. The bot is the
referee and, without a challenged member, the Black player. It seats players
from their per-instance keyed `sender_addr` (the page's `webxdc.selfAddr`),
accepts a move only from the player whose turn it is, for the current round and
ply, and only when the rules allow it, then publishes the authoritative
`board` update (`seats`, `moves` in UCI, `result`, `offer`, `votes`). The page
replays the move list with the same rules; a member's crafted `board` is
ignored because the Yapp accepts only the deployer's board.

`chess-rules.mjs` is a copy of the Yapp's `logic.js`, so the referee and the
page agree on every rule: castling, en passant, promotion, checkmate,
stalemate and the automatic draws. Players can resign, offer and accept a
draw, and vote for a rematch with colours swapped. The bot plays a mate in
one, else its most valuable capture, else a varied quiet move. A restart
resumes every game from kv. Raw account ids stay private in kv.

Run its fake-server test with `node --test` in this folder.
