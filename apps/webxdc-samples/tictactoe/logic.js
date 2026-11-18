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

function compareOp(left, right) {
  if (left.at !== right.at) return left.at - right.at;
  if (left.by !== right.by) return left.by < right.by ? -1 : 1;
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
export function updateSender(update) {
  const verified = update?.yappers?.sender?.addr;
  const payload = update?.payload ?? {};
  const info = update?.info ?? {};
  return {
    addr: typeof verified === "string" && verified ? verified : stringOrEmpty(payload.by),
    name:
      stringOrEmpty(payload.byName) ||
      stringOrEmpty(info.senderName) ||
      stringOrEmpty(info.sender),
  };
}

export function initialState() {
  return { joins: {}, moves: {}, votes: {} };
}

export function reduce(state, update) {
  const payload = update?.payload ?? update;
  if (!payload || payload.v !== VERSION) return state;
  const sender = updateSender(update);
  if (!sender.addr) return state;
  const base = {
    op: stringOrEmpty(payload.op).slice(0, 128),
    at: numberOrZero(payload.at),
    by: sender.addr,
    byName: sender.name.slice(0, 80),
  };
  if (!base.op) return state;

  if (payload.kind === "join") {
    if (state.joins[base.op]) return state;
    return {
      ...state,
      joins: { ...state.joins, [base.op]: { ...base, prev: previous(payload.prev) } },
    };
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
    return {
      ...state,
      moves: {
        ...state.moves,
        [base.op]: {
          ...base,
          prev: previous(payload.prev),
          cell: payload.cell,
          round: payload.round,
        },
      },
    };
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
    return {
      ...state,
      votes: { ...state.votes, [base.op]: { ...base, round: payload.round } },
    };
  }

  return state;
}

// One predecessor chain, selected by the smallest (at, by, op) at every fork.
// A node whose predecessor is missing is not reachable and never played.
function chain(nodes) {
  const children = new Map();
  for (const node of nodes) {
    const key = node.prev ?? null;
    if (!children.has(key)) children.set(key, []);
    children.get(key).push(node);
  }
  for (const list of children.values()) list.sort(compareOp);
  const result = [];
  const seen = new Set();
  let current = (children.get(null) ?? [])[0];
  while (current && !seen.has(current.op)) {
    seen.add(current.op);
    result.push(current);
    current = (children.get(current.op) ?? [])[0];
  }
  return result;
}

// Joins are not turns: two peers may both join before hearing from each other.
// A deterministic causal order keeps both, respecting `prev` when it is known.
function causalOrder(nodes) {
  const known = new Set(nodes.map((node) => node.op));
  const children = new Map();
  const waiting = new Map(nodes.map((node) => [node.op, 0]));
  for (const node of nodes) {
    if (node.prev && known.has(node.prev)) {
      waiting.set(node.op, 1);
      if (!children.has(node.prev)) children.set(node.prev, []);
      children.get(node.prev).push(node);
    }
  }
  const ready = nodes.filter((node) => waiting.get(node.op) === 0).sort(compareOp);
  const result = [];
  while (ready.length > 0) {
    const node = ready.shift();
    result.push(node);
    for (const child of (children.get(node.op) ?? []).slice().sort(compareOp)) {
      waiting.set(child.op, waiting.get(child.op) - 1);
      if (waiting.get(child.op) === 0) {
        ready.push(child);
        ready.sort(compareOp);
      }
    }
  }
  return result;
}

export function joinTail(state) {
  const joins = causalOrder(Object.values(state.joins));
  return joins.length > 0 ? joins[joins.length - 1].op : null;
}

function playersOf(state) {
  const players = [];
  for (const join of causalOrder(Object.values(state.joins))) {
    if (players.length >= 2) break;
    if (!players.some((player) => player.addr === join.by)) {
      players.push({ addr: join.by, name: join.byName });
    }
  }
  return players;
}

function currentRound(state, players) {
  if (players.length < 2) return 0;
  let round = 0;
  while (round < MAX_ROUND) {
    const voters = new Set(
      Object.values(state.votes)
        .filter(
          (vote) =>
            vote.round === round &&
            players.some((player) => player.addr === vote.by),
        )
        .map((vote) => vote.by),
    );
    if (voters.size < 2) return round;
    round += 1;
  }
  return MAX_ROUND;
}

export function hasVoted(state, round, addr) {
  return Object.values(state.votes).some(
    (vote) => vote.round === round && vote.by === addr,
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
  const players = playersOf(state);
  const round = currentRound(state, players);
  const byPlayer = new Set(players.map((player) => player.addr));
  const moves = chain(
    Object.values(state.moves).filter(
      (move) => move.round === round && byPlayer.has(move.by),
    ),
  );

  const board = Array(9).fill(null);
  let head = null;
  let played = 0;
  let invalid = false;
  for (let index = 0; index < moves.length; index += 1) {
    const move = moves[index];
    const player = players[index % 2];
    if (
      !player ||
      move.by !== player.addr ||
      !Number.isInteger(move.cell) ||
      move.cell < 0 ||
      move.cell > 8 ||
      board[move.cell] !== null
    ) {
      invalid = true;
      break;
    }
    board[move.cell] = index % 2 === 0 ? "X" : "O";
    head = move.op;
    played = index + 1;
  }

  const winner = winnerOf(board);
  const draw = !winner && board.every((cell) => cell !== null);
  const open = players.length === 2 && !winner && !draw && !invalid;
  return {
    players,
    round,
    board,
    head,
    played,
    winner,
    draw,
    invalid,
    nextAddr: open ? players[played % 2].addr : null,
    active: open,
  };
}

export function createJoin(identity, state, now = Date.now()) {
  return {
    v: VERSION,
    kind: "join",
    prev: joinTail(state),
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
