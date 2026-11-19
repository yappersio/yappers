// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Tic-tac-toe's update engine. Joins, moves and rematch votes are operations;
// the game is derived from a deterministic chain, so delivery order does not
// change the board. The DOM lives in app.js.

export const VERSION = 1;
export const MAX_ROUND = 10_000;

const LINES = [
  [0, 1, 2],
  [3, 4, 5],
  [6, 7, 8],
  [0, 3, 6],
  [1, 4, 7],
  [2, 5, 8],
  [0, 4, 8],
  [2, 4, 6],
];

function numberOrZero(value) {
  return typeof value === "number" && Number.isFinite(value) ? value : 0;
}

function stringOrEmpty(value) {
  return typeof value === "string" ? value : "";
}

function previous(value) {
  return typeof value === "string" && value.length > 0 && value.length <= 128 ? value : null;
}

// The host-verified author sequence orders one sender's operations. A crafted
// payload `at` cannot move an operation before or after another.
function compareNode(left, right) {
  if (left.by !== right.by) return left.by < right.by ? -1 : 1;
  if (left.sequence !== right.sequence) return left.sequence - right.sequence;
  if (left.op !== right.op) return left.op < right.op ? -1 : 1;
  return 0;
}

function newOpId(identity, now) {
  const random =
    globalThis.crypto?.randomUUID?.() ??
    Math.random().toString(36).slice(2) + Math.random().toString(36).slice(2);
  return `${identity.addr.slice(0, 16)}-${now}-${random}`;
}

// The host-verified sender when a Yappers host delivered the update, else the
// standard webxdc payload fallback. Names are display data, never identity.
// The sequence is the author's own; it orders that author's operations.
export function updateSender(update) {
  const verified = update?.yappers?.sender?.addr;
  const payload = update?.payload ?? {};
  const info = update?.info ?? {};
  const sequence = update?.yappers?.sequence;
  return {
    addr: typeof verified === "string" && verified ? verified : stringOrEmpty(payload.by),
    name:
      stringOrEmpty(payload.byName) ||
      stringOrEmpty(info.senderName) ||
      stringOrEmpty(info.sender),
    sequence:
      typeof sequence === "number" && Number.isFinite(sequence) ? sequence : null,
  };
}

export function initialState() {
  return {
    joins: {},
    moves: {},
    votes: {},
    movesByRound: {},
    votesByRound: {},
  };
}

export function reduce(state, update) {
  const payload = update?.payload ?? update;
  if (!payload || payload.v !== VERSION) return state;
  const sender = updateSender(update);
  if (!sender.addr) return state;
  const base = {
    op: stringOrEmpty(payload.op).slice(0, 128),
    at: numberOrZero(payload.at),
    sequence: sender.sequence ?? numberOrZero(payload.at),
    by: sender.addr,
    byName: sender.name.slice(0, 80),
  };
  if (!base.op) return state;

  if (payload.kind === "join") {
    if (state.joins[base.op]) return state;
    state.joins[base.op] = base;
    return state;
  }

  if (payload.kind === "move") {
    if (state.moves[base.op]) return state;
    if (
      !Number.isInteger(payload.cell) ||
      payload.cell < 0 ||
      payload.cell > 8 ||
      !Number.isInteger(payload.round) ||
      payload.round < 0 ||
      payload.round > MAX_ROUND
    ) {
      return state;
    }
    const roster = Array.isArray(payload.roster)
      ? payload.roster
          .filter((op) => typeof op === "string" && op.length > 0 && op.length <= 128)
          .slice(0, 2)
      : [];
    const move = {
      ...base,
      prev: previous(payload.prev),
      cell: payload.cell,
      round: payload.round,
      roster,
    };
    state.moves[base.op] = move;
    (state.movesByRound[move.round] ??= {})[base.op] = move;
    return state;
  }

  if (payload.kind === "rematch") {
    if (state.votes[base.op]) return state;
    if (
      !Number.isInteger(payload.round) ||
      payload.round < 0 ||
      payload.round > MAX_ROUND
    ) {
      return state;
    }
    const vote = { ...base, round: payload.round };
    state.votes[base.op] = vote;
    (state.votesByRound[vote.round] ??= {})[base.op] = vote;
    return state;
  }

  return state;
}

// Joins are not turns: two peers may both join before hearing from each other.
// The verified sender and the author's sequence, never the payload's `at`,
// decide the two candidates.
function candidatesOf(state) {
  const players = [];
  for (const join of Object.values(state.joins).sort(compareNode)) {
    if (players.length >= 2) break;
    if (!players.some((player) => player.addr === join.by)) {
      players.push({ addr: join.by, name: join.byName, join: join.op });
    }
  }
  return players;
}

// The first move names the two joins its author played with, so a join that
// arrives later is a spectator. The sample is client-authoritative: a
// modified player can lie in its own move, but no spectator can rewrite one.
function frozenPlayers(state, candidates) {
  const roots = Object.values(state.movesByRound[0] ?? {}).filter(
    (move) =>
      move.prev === null &&
      move.roster.length > 0 &&
      candidates.some((player) => player.addr === move.by),
  );
  if (roots.length === 0) return candidates;
  const expected = candidates[0]?.addr;
  const eligible = roots.filter((move) => move.by === expected);
  const root = [...(eligible.length > 0 ? eligible : roots)].sort(compareNode)[0];
  const players = [];
  for (const op of root.roster) {
    const join = state.joins[op];
    if (!join || players.some((player) => player.addr === join.by)) continue;
    players.push({ addr: join.by, name: join.byName, join: join.op });
    if (players.length === 2) break;
  }
  return players.length === 2 ? players : candidates;
}

// Walk the one legal next move for the expected player. A sibling from the
// wrong player, a repeated cell or a fork not rooted at the round start is
// skipped, so one bad update cannot freeze the game.
function validChain(moves, players) {
  if (players.length < 2) return [];
  const children = new Map();
  for (const move of moves) {
    if (!children.has(move.prev)) children.set(move.prev, []);
    children.get(move.prev).push(move);
  }
  for (const list of children.values()) list.sort(compareNode);
  const legal = (move) =>
    Number.isInteger(move.cell) && move.cell >= 0 && move.cell <= 8;
  const result = [];
  const seen = new Set();
  let current = (children.get(null) ?? []).find(
    (move) => move.by === players[0].addr && legal(move),
  );
  while (current && !seen.has(current.op)) {
    const index = result.length;
    if (
      current.by !== players[index % 2].addr ||
      !legal(current) ||
      result.some((move) => move.cell === current.cell)
    ) {
      break;
    }
    seen.add(current.op);
    result.push(current);
    const next = players[(index + 1) % 2].addr;
    current = (children.get(current.op) ?? []).find(
      (move) =>
        move.by === next &&
        legal(move) &&
        !result.some((played) => played.cell === move.cell),
    );
  }
  return result;
}

function currentRound(state, players) {
  if (players.length < 2) return 0;
  const playerSet = new Set(players.map((player) => player.addr));
  let round = 0;
  while (round < MAX_ROUND) {
    const bucket = state.votesByRound[round];
    if (!bucket) return round;
    const voters = new Set(
      Object.values(bucket)
        .filter((vote) => playerSet.has(vote.by))
        .map((vote) => vote.by),
    );
    if (voters.size < 2) return round;
    round += 1;
  }
  return MAX_ROUND;
}

export function hasVoted(state, round, addr) {
  return Object.values(state.votesByRound[round] ?? {}).some(
    (vote) => vote.by === addr,
  );
}

function winnerOf(board) {
  for (const [a, b, c] of LINES) {
    if (board[a] && board[a] === board[b] && board[a] === board[c]) {
      return board[a];
    }
  }
  return null;
}

// A claimed name is shown only beside the verified address, so a payload
// cannot make one person look like another.
export function displayName(name, addr) {
  const short = typeof addr === "string" ? addr.slice(0, 8) : "";
  if (name && short) return `${name} (${short})`;
  return name || short;
}

export function derive(state) {
  const candidates = candidatesOf(state);
  const players = frozenPlayers(state, candidates);
  const round = currentRound(state, players);
  const byPlayer = new Set(players.map((player) => player.addr));
  const moves = validChain(
    Object.values(state.movesByRound[round] ?? {}).filter((move) =>
      byPlayer.has(move.by),
    ),
    players,
  );

  const board = Array(9).fill(null);
  let head = null;
  for (let index = 0; index < moves.length; index += 1) {
    board[moves[index].cell] = index % 2 === 0 ? "X" : "O";
    head = moves[index].op;
  }

  const winner = winnerOf(board);
  const draw = !winner && board.every((cell) => cell !== null);
  const open = players.length === 2 && !winner && !draw;
  return {
    players,
    round,
    board,
    head,
    played: moves.length,
    winner,
    draw,
    nextAddr: open ? players[moves.length % 2].addr : null,
    active: open,
  };
}

export function createJoin(identity, now = Date.now()) {
  return {
    v: VERSION,
    kind: "join",
    by: identity.addr,
    byName: identity.name,
    at: now,
    op: newOpId(identity, now),
  };
}

export function createMove(derived, cell, identity, now = Date.now()) {
  if (!derived.active || derived.nextAddr !== identity.addr) return null;
  if (!Number.isInteger(cell) || cell < 0 || cell > 8 || derived.board[cell]) {
    return null;
  }
  return {
    v: VERSION,
    kind: "move",
    round: derived.round,
    prev: derived.head,
    cell,
    roster: derived.players.map((player) => player.join),
    by: identity.addr,
    byName: identity.name,
    at: now,
    op: newOpId(identity, now),
  };
}

export function createRematch(derived, state, identity, now = Date.now()) {
  if (!derived.players.some((player) => player.addr === identity.addr)) {
    return null;
  }
  if (hasVoted(state, derived.round, identity.addr)) return null;
  return {
    v: VERSION,
    kind: "rematch",
    round: derived.round,
    by: identity.addr,
    byName: identity.name,
    at: now,
    op: newOpId(identity, now),
  };
}
