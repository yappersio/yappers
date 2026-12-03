// A verbatim copy of yapps/chess/logic.js from the official Yapps repository
// (github.com/yappersio/yappers-official-yapps), so the referee validates with
// exactly the rules the page replays. Keep the two in step.

// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Chess: a pure rules engine and the shared update engine. The DOM lives in
// app.js.
//
// The rules engine knows every legal move (castling, en passant, promotion),
// check, checkmate, stalemate and the automatic draws (threefold repetition,
// the fifty-move rule, insufficient material), and writes moves in SAN.
//
// The update engine has two modes:
//
// - Peer to peer (no referee). Seat claims, moves, resignations, draw offers
//   and rematch votes are operations. Every move names the move it follows, so
//   the game is one deterministic chain: from each position the first legal
//   move by the side to move (ordered by verified sender, then the author's
//   sequence, then the op id) is played. Delivery order, drops that are later
//   repaired and duplicates never fork the game, and an out-of-turn, illegal
//   or spectator move is skipped by every peer alike.
// - Refereed. When the instance's deployer (`webxdc.yappers.deployer`)
//   publishes a "board" update, that bot owns the game: members send
//   requests and only the deployer's newest board (by its own sequence)
//   counts. The same rules engine replays its move list.

export const VERSION = 1;
export const MAX_ROUND = 10_000;
export const START_FEN = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

// ---------------------------------------------------------------------------
// Rules engine. Squares are 0..63: a1 = 0, h1 = 7, a8 = 56. Pieces are FEN
// letters, upper case for White.

const FILES = "abcdefgh";
const KNIGHT = [[1, 2], [2, 1], [2, -1], [1, -2], [-1, -2], [-2, -1], [-2, 1], [-1, 2]];
const KING = [[1, 0], [1, 1], [0, 1], [-1, 1], [-1, 0], [-1, -1], [0, -1], [1, -1]];
const DIAGONAL = [[1, 1], [1, -1], [-1, 1], [-1, -1]];
const STRAIGHT = [[1, 0], [-1, 0], [0, 1], [0, -1]];
const PROMOTIONS = ["q", "r", "b", "n"];
const UCI = /^[a-h][1-8][a-h][1-8][qrbn]?$/;

const at = (file, rank) => rank * 8 + file;
const onBoard = (file, rank) => file >= 0 && file < 8 && rank >= 0 && rank < 8;
const typeOf = (piece) => piece.toLowerCase();
export const opposite = (color) => (color === "w" ? "b" : "w");

export function squareName(square) {
  return FILES[square % 8] + (Math.floor(square / 8) + 1);
}

export function parseSquare(name) {
  if (typeof name !== "string" || !/^[a-h][1-8]$/.test(name)) return -1;
  return at(name.charCodeAt(0) - 97, name.charCodeAt(1) - 49);
}

export function colorOf(piece) {
  if (!piece) return null;
  return piece === piece.toUpperCase() ? "w" : "b";
}

export function fromFen(fen) {
  if (typeof fen !== "string") return null;
  const parts = fen.trim().split(/\s+/);
  if (parts.length < 4) return null;
  const rows = parts[0].split("/");
  if (rows.length !== 8) return null;
  const board = Array(64).fill(null);
  for (let row = 0; row < 8; row += 1) {
    const rank = 7 - row;
    let file = 0;
    for (const char of rows[row]) {
      if (/[1-8]/.test(char)) {
        file += Number(char);
      } else if (/[pnbrqkPNBRQK]/.test(char)) {
        if (file > 7) return null;
        board[at(file, rank)] = char;
        file += 1;
      } else {
        return null;
      }
    }
    if (file !== 8) return null;
  }
  if (parts[1] !== "w" && parts[1] !== "b") return null;
  const castling = {
    K: parts[2].includes("K"),
    Q: parts[2].includes("Q"),
    k: parts[2].includes("k"),
    q: parts[2].includes("q"),
  };
  const ep = parts[3] === "-" ? null : parseSquare(parts[3]);
  if (ep === -1) return null;
  const halfmove = Number.parseInt(parts[4] ?? "0", 10);
  const fullmove = Number.parseInt(parts[5] ?? "1", 10);
  return {
    board,
    turn: parts[1],
    castling,
    ep,
    halfmove: Number.isInteger(halfmove) && halfmove >= 0 ? halfmove : 0,
    fullmove: Number.isInteger(fullmove) && fullmove >= 1 ? fullmove : 1,
  };
}

function castlingText(castling) {
  const text = ["K", "Q", "k", "q"].filter((key) => castling[key]).join("");
  return text || "-";
}

export function toFen(position) {
  const rows = [];
  for (let rank = 7; rank >= 0; rank -= 1) {
    let row = "";
    let empty = 0;
    for (let file = 0; file < 8; file += 1) {
      const piece = position.board[at(file, rank)];
      if (piece) {
        if (empty) row += empty;
        empty = 0;
        row += piece;
      } else {
        empty += 1;
      }
    }
    if (empty) row += empty;
    rows.push(row);
  }
  const ep = position.ep === null ? "-" : squareName(position.ep);
  return `${rows.join("/")} ${position.turn} ${castlingText(position.castling)} ${ep} ${position.halfmove} ${position.fullmove}`;
}

export function isAttacked(board, target, by) {
  const file = target % 8;
  const rank = Math.floor(target / 8);
  const white = by === "w";
  const pawnRank = white ? rank - 1 : rank + 1;
  const pawn = white ? "P" : "p";
  for (const step of [-1, 1]) {
    if (onBoard(file + step, pawnRank) && board[at(file + step, pawnRank)] === pawn) return true;
  }
  const knight = white ? "N" : "n";
  for (const [df, dr] of KNIGHT) {
    if (onBoard(file + df, rank + dr) && board[at(file + df, rank + dr)] === knight) return true;
  }
  const king = white ? "K" : "k";
  for (const [df, dr] of KING) {
    if (onBoard(file + df, rank + dr) && board[at(file + df, rank + dr)] === king) return true;
  }
  const queen = white ? "Q" : "q";
  const rays = [
    [DIAGONAL, white ? "B" : "b"],
    [STRAIGHT, white ? "R" : "r"],
  ];
  for (const [directions, slider] of rays) {
    for (const [df, dr] of directions) {
      let f = file + df;
      let r = rank + dr;
      while (onBoard(f, r)) {
        const piece = board[at(f, r)];
        if (piece) {
          if (piece === slider || piece === queen) return true;
          break;
        }
        f += df;
        r += dr;
      }
    }
  }
  return false;
}

function kingSquare(board, color) {
  return board.indexOf(color === "w" ? "K" : "k");
}

export function inCheck(position) {
  const king = kingSquare(position.board, position.turn);
  return king >= 0 && isAttacked(position.board, king, opposite(position.turn));
}

function pseudoMoves(position) {
  const { board, turn } = position;
  const enemy = opposite(turn);
  const moves = [];
  const add = (from, to, extra = {}) =>
    moves.push({
      from,
      to,
      piece: board[from],
      captured: board[to] ?? null,
      promotion: null,
      flag: null,
      ...extra,
    });
  for (let from = 0; from < 64; from += 1) {
    const piece = board[from];
    if (!piece || colorOf(piece) !== turn) continue;
    const file = from % 8;
    const rank = Math.floor(from / 8);
    const type = typeOf(piece);
    if (type === "p") {
      const dir = turn === "w" ? 1 : -1;
      const lastRank = turn === "w" ? 7 : 0;
      const pawnTo = (to, extra = {}) => {
        if (Math.floor(to / 8) === lastRank) {
          for (const promotion of PROMOTIONS) add(from, to, { ...extra, promotion });
        } else {
          add(from, to, extra);
        }
      };
      const one = rank + dir;
      if (onBoard(file, one) && !board[at(file, one)]) {
        pawnTo(at(file, one));
        const two = rank + 2 * dir;
        if (rank === (turn === "w" ? 1 : 6) && !board[at(file, two)]) {
          add(from, at(file, two), { flag: "double" });
        }
      }
      for (const step of [-1, 1]) {
        if (!onBoard(file + step, one)) continue;
        const to = at(file + step, one);
        const target = board[to];
        if (target && colorOf(target) === enemy) {
          pawnTo(to);
        } else if (!target && to === position.ep) {
          add(from, to, { flag: "ep", captured: turn === "w" ? "p" : "P" });
        }
      }
      continue;
    }
    if (type === "n" || type === "k") {
      for (const [df, dr] of type === "n" ? KNIGHT : KING) {
        if (!onBoard(file + df, rank + dr)) continue;
        const to = at(file + df, rank + dr);
        if (colorOf(board[to]) !== turn) add(from, to);
      }
      if (type === "k") {
        const home = turn === "w" ? 4 : 60;
        const rook = turn === "w" ? "R" : "r";
        const short = turn === "w" ? position.castling.K : position.castling.k;
        const long = turn === "w" ? position.castling.Q : position.castling.q;
        if (from === home && (short || long) && !isAttacked(board, home, enemy)) {
          if (
            short &&
            board[home + 3] === rook &&
            !board[home + 1] &&
            !board[home + 2] &&
            !isAttacked(board, home + 1, enemy) &&
            !isAttacked(board, home + 2, enemy)
          ) {
            add(from, home + 2, { flag: "castle" });
          }
          if (
            long &&
            board[home - 4] === rook &&
            !board[home - 1] &&
            !board[home - 2] &&
            !board[home - 3] &&
            !isAttacked(board, home - 1, enemy) &&
            !isAttacked(board, home - 2, enemy)
          ) {
            add(from, home - 2, { flag: "castle" });
          }
        }
      }
      continue;
    }
    const directions =
      type === "b" ? DIAGONAL : type === "r" ? STRAIGHT : [...DIAGONAL, ...STRAIGHT];
    for (const [df, dr] of directions) {
      let f = file + df;
      let r = rank + dr;
      while (onBoard(f, r)) {
        const to = at(f, r);
        const target = board[to];
        if (target) {
          if (colorOf(target) === enemy) add(from, to);
          break;
        }
        add(from, to);
        f += df;
        r += dr;
      }
    }
  }
  return moves;
}

export function applyMove(position, move) {
  const board = position.board.slice();
  const turn = position.turn;
  board[move.to] = move.promotion
    ? turn === "w"
      ? move.promotion.toUpperCase()
      : move.promotion
    : board[move.from];
  board[move.from] = null;
  if (move.flag === "ep") board[move.to + (turn === "w" ? -8 : 8)] = null;
  if (move.flag === "castle") {
    if (move.to > move.from) {
      board[move.from + 1] = board[move.from + 3];
      board[move.from + 3] = null;
    } else {
      board[move.from - 1] = board[move.from - 4];
      board[move.from - 4] = null;
    }
  }
  const castling = { ...position.castling };
  for (const square of [move.from, move.to]) {
    if (square === 0) castling.Q = false;
    if (square === 7) castling.K = false;
    if (square === 56) castling.q = false;
    if (square === 63) castling.k = false;
    if (square === 4) castling.K = castling.Q = false;
    if (square === 60) castling.k = castling.q = false;
  }
  const reset = typeOf(move.piece) === "p" || Boolean(move.captured);
  return {
    board,
    turn: opposite(turn),
    castling,
    ep: move.flag === "double" ? (move.from + move.to) / 2 : null,
    halfmove: reset ? 0 : position.halfmove + 1,
    fullmove: position.fullmove + (turn === "b" ? 1 : 0),
  };
}

export function legalMoves(position) {
  const turn = position.turn;
  return pseudoMoves(position).filter((move) => {
    const after = applyMove(position, move);
    const king = kingSquare(after.board, turn);
    return king < 0 || !isAttacked(after.board, king, opposite(turn));
  });
}

export function moveUci(move) {
  return squareName(move.from) + squareName(move.to) + (move.promotion ?? "");
}

export function validUci(value) {
  return typeof value === "string" && UCI.test(value);
}

function sanBody(move, legal) {
  if (move.flag === "castle") return move.to > move.from ? "O-O" : "O-O-O";
  const type = typeOf(move.piece);
  const target = squareName(move.to);
  if (type === "p") {
    const capture = move.captured ? `${FILES[move.from % 8]}x` : "";
    const promotion = move.promotion ? `=${move.promotion.toUpperCase()}` : "";
    return capture + target + promotion;
  }
  const rivals = legal.filter(
    (other) => other.piece === move.piece && other.to === move.to && other.from !== move.from,
  );
  let hint = "";
  if (rivals.length > 0) {
    const name = squareName(move.from);
    const sameFile = rivals.some((other) => other.from % 8 === move.from % 8);
    const sameRank = rivals.some(
      (other) => Math.floor(other.from / 8) === Math.floor(move.from / 8),
    );
    hint = !sameFile ? name[0] : !sameRank ? name[1] : name;
  }
  return type.toUpperCase() + hint + (move.captured ? "x" : "") + target;
}

/// SAN of a legal `move` in `position`, with + or # when it checks or mates.
export function toSan(position, move, legal = legalMoves(position)) {
  const after = applyMove(position, move);
  let suffix = "";
  if (inCheck(after)) suffix = legalMoves(after).length === 0 ? "#" : "+";
  return sanBody(move, legal) + suffix;
}

export function insufficientMaterial(board) {
  const minors = [];
  for (let square = 0; square < 64; square += 1) {
    const piece = board[square];
    if (!piece) continue;
    const type = typeOf(piece);
    if (type === "k") continue;
    if (type === "p" || type === "r" || type === "q") return false;
    minors.push({ type, square });
  }
  if (minors.length <= 1) return true;
  if (minors.every((minor) => minor.type === "b")) {
    const shade = (square) => ((square % 8) + Math.floor(square / 8)) % 2;
    return minors.every((minor) => shade(minor.square) === shade(minors[0].square));
  }
  return false;
}

function positionKey(position, legal) {
  const ep =
    position.ep !== null && legal.some((move) => move.flag === "ep")
      ? squareName(position.ep)
      : "-";
  return `${position.board.map((piece) => piece ?? ".").join("")} ${position.turn} ${castlingText(position.castling)} ${ep}`;
}

function naturalResult(position, legal, repeats) {
  if (legal.length === 0) {
    return inCheck(position)
      ? { kind: "checkmate", winner: opposite(position.turn) }
      : { kind: "stalemate", winner: null };
  }
  if (repeats >= 3) return { kind: "repetition", winner: null };
  if (position.halfmove >= 100) return { kind: "fifty", winner: null };
  if (insufficientMaterial(position.board)) return { kind: "material", winner: null };
  return null;
}

/// A game in progress: its position, the legal moves, the SAN history and the
/// result the rules impose (checkmate, stalemate or an automatic draw).
export function newGame(fen = START_FEN) {
  const position = fromFen(fen);
  if (!position) throw new Error("invalid FEN");
  const legal = legalMoves(position);
  const key = positionKey(position, legal);
  return {
    position,
    legal,
    legalUci: new Set(legal.map(moveUci)),
    history: [],
    repeats: new Map([[key, 1]]),
    result: naturalResult(position, legal, 1),
  };
}

/// Play `uci` if it is legal and the game is not over; false otherwise.
export function playUci(game, uci) {
  if (game.result || !game.legalUci.has(uci)) return false;
  const move = game.legal.find((candidate) => moveUci(candidate) === uci);
  const before = game.position;
  const position = applyMove(before, move);
  const legal = legalMoves(position);
  const check = inCheck(position);
  const san = sanBody(move, game.legal) + (check ? (legal.length === 0 ? "#" : "+") : "");
  const key = positionKey(position, legal);
  const repeats = (game.repeats.get(key) ?? 0) + 1;
  game.repeats.set(key, repeats);
  game.position = position;
  game.legal = legal;
  game.legalUci = new Set(legal.map(moveUci));
  game.history.push({ uci, san, from: move.from, to: move.to, color: before.turn });
  game.result = naturalResult(position, legal, repeats);
  return true;
}

/// Count leaf nodes to `depth`; the standard check of a move generator.
export function perft(position, depth) {
  if (depth === 0) return 1;
  const moves = legalMoves(position);
  if (depth === 1) return moves.length;
  let total = 0;
  for (const move of moves) total += perft(applyMove(position, move), depth - 1);
  return total;
}

// ---------------------------------------------------------------------------
// Update engine.

const RESULT_KINDS = new Set([
  "checkmate",
  "stalemate",
  "repetition",
  "fifty",
  "material",
  "resign",
  "agreed",
]);

function numberOrZero(value) {
  return typeof value === "number" && Number.isFinite(value) ? value : 0;
}

function stringOrEmpty(value) {
  return typeof value === "string" ? value : "";
}

function opId(value) {
  return typeof value === "string" && value.length > 0 && value.length <= 128 ? value : null;
}

function roundOf(value) {
  return Number.isInteger(value) && value >= 0 && value <= MAX_ROUND ? value : null;
}

// One author's operations are ordered by the host-verified author sequence,
// never by a payload's `at`. Different authors are ordered by address.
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
  return `${String(identity.addr).slice(0, 16)}-${now}-${random}`.slice(0, 128);
}

// The host-verified sender when a Yappers host delivered the update, else the
// standard webxdc payload fallback. Names are display data, never identity.
export function updateSender(update) {
  const verified = update?.yappers?.sender?.addr;
  const payload = update?.payload ?? {};
  const info = update?.info ?? {};
  const sequence = update?.yappers?.sequence;
  const isVerified = typeof verified === "string" && verified.length > 0;
  return {
    addr: isVerified ? verified : stringOrEmpty(payload.by),
    verified: isVerified,
    name:
      stringOrEmpty(payload.byName) ||
      stringOrEmpty(info.senderName) ||
      stringOrEmpty(info.sender),
    sequence: typeof sequence === "number" && Number.isFinite(sequence) ? sequence : null,
  };
}

// A claimed name is shown only beside the verified address, so a payload
// cannot make one person look like another.
export function displayName(name, addr) {
  const short = typeof addr === "string" ? addr.slice(0, 8) : "";
  if (name && short) return `${name} (${short})`;
  return name || short;
}

export function initialState() {
  return {
    ops: {},
    sits: {},
    sitRev: 0,
    rounds: {},
    base: null,
    referee: null,
  };
}

function bucketOf(state, round) {
  return (state.rounds[round] ??= { moves: {}, events: {}, votes: {}, rev: 0 });
}

function store(state, node) {
  state.ops[node.op] = node;
  if (node.kind === "sit") {
    state.sits[node.op] = node;
    state.sitRev += 1;
    return;
  }
  const bucket = bucketOf(state, node.round);
  const shelf = node.kind === "move" ? "moves" : node.kind === "rematch" ? "votes" : "events";
  bucket[shelf][node.op] = node;
  bucket.rev += 1;
}

function refereeBoard(payload, sequence) {
  const seat = (value) =>
    typeof value === "string" && value.length > 0 && value.length <= 128 ? value : null;
  const name = (value) => stringOrEmpty(value).slice(0, 80);
  const moves = Array.isArray(payload.moves)
    ? payload.moves.filter(validUci).slice(0, 2_000)
    : [];
  const result =
    payload.result &&
    RESULT_KINDS.has(payload.result.kind) &&
    (payload.result.winner === "w" || payload.result.winner === "b" || payload.result.winner === null ||
      payload.result.winner === undefined)
      ? { kind: payload.result.kind, winner: payload.result.winner ?? null }
      : null;
  return {
    sequence,
    round: roundOf(payload.round) ?? 0,
    seats: { w: seat(payload.seats?.w), b: seat(payload.seats?.b) },
    names: { w: name(payload.names?.w), b: name(payload.names?.b) },
    moves,
    result,
    offer: payload.offer === "w" || payload.offer === "b" ? payload.offer : null,
    votes: Array.isArray(payload.votes)
      ? payload.votes.filter((addr) => seat(addr)).slice(0, 2)
      : [],
    key: JSON.stringify(payload),
  };
}

export function reduce(state, update, deployer = null) {
  const payload = update?.payload ?? update;
  if (update?.yappers?.carry === true) return loadCarry(state, payload);
  if (!payload || typeof payload !== "object" || payload.v !== VERSION) return state;
  const sender = updateSender(update);
  if (!sender.addr) return state;

  // The referee's board: only the deployer's, and only its newest by the
  // deployer's own sequence, so arrival order never matters.
  if (payload.kind === "board") {
    if (!deployer || !sender.verified || sender.addr !== deployer) return state;
    const board = refereeBoard(payload, sender.sequence ?? 0);
    const current = state.referee;
    if (
      !current ||
      board.sequence > current.sequence ||
      (board.sequence === current.sequence && board.key > current.key)
    ) {
      state.referee = board;
    }
    return state;
  }

  const op = opId(payload.op);
  if (!op) return state;
  const provisional = sender.sequence === null;
  const existing = state.ops[op];
  if (existing) {
    // This device's own echo arrived with its verified sequence.
    if (existing.provisional && !provisional && existing.by === sender.addr) {
      existing.sequence = sender.sequence;
      existing.provisional = false;
      if (existing.kind === "sit") state.sitRev += 1;
      else bucketOf(state, existing.round).rev += 1;
    }
    return state;
  }
  const node = {
    op,
    kind: payload.kind,
    by: sender.addr.slice(0, 128),
    byName: sender.name.slice(0, 80),
    at: numberOrZero(payload.at),
    sequence: sender.sequence ?? numberOrZero(payload.at),
    provisional,
  };

  if (payload.kind === "sit") {
    if (payload.color !== "w" && payload.color !== "b") return state;
    node.color = payload.color;
    node.seen = Array.isArray(payload.seen) ? payload.seen.filter(opId).slice(0, 32) : [];
    store(state, node);
    return state;
  }

  const round = roundOf(payload.round);
  if (round === null) return state;
  node.round = round;

  if (payload.kind === "move") {
    if (!validUci(payload.uci)) return state;
    node.uci = payload.uci;
    node.prev = opId(payload.prev);
    node.roster = Array.isArray(payload.roster) ? payload.roster.filter(opId).slice(0, 2) : [];
  } else if (payload.kind === "resign" || payload.kind === "offer") {
    node.prev = opId(payload.prev);
  } else if (payload.kind === "accept") {
    node.prev = opId(payload.prev);
    node.offer = opId(payload.offer);
    if (!node.offer) return state;
  } else if (payload.kind !== "rematch") {
    return state;
  }
  store(state, node);
  return state;
}

// ---------------------------------------------------------------------------
// Compaction carry (`webxdc.yappers.exportState` / `update.yappers.carry`).

const MAX_CARRIED = 4_096;

function stripNode(node) {
  const copy = { op: node.op, kind: node.kind, by: node.by, byName: node.byName, at: node.at, sequence: node.sequence, round: node.round };
  if ("prev" in node) copy.prev = node.prev;
  if (node.uci) copy.uci = node.uci;
  if (node.offer) copy.offer = node.offer;
  return copy;
}

function carriedPlayer(player) {
  if (!player || typeof player.addr !== "string" || !player.addr) return null;
  return {
    addr: player.addr.slice(0, 128),
    name: stringOrEmpty(player.name).slice(0, 80),
    sit: stringOrEmpty(player.sit).slice(0, 128),
  };
}

/// What a compacted room starts from: the two players and the current
/// round's operations. Earlier rounds are finished.
export function exportState(state) {
  if (state.referee) {
    return { v: VERSION, kind: "carry", referee: state.referee.key };
  }
  const game = derive(state);
  const nodes = [];
  const bucket = state.rounds[game.round];
  if (bucket) {
    for (const shelf of ["moves", "events", "votes"]) {
      for (const node of Object.values(bucket[shelf])) nodes.push(stripNode(node));
    }
  }
  const players = playersOf(state);
  return {
    v: VERSION,
    kind: "carry",
    round: game.round,
    players: {
      a: players.a ? { ...players.a } : null,
      b: players.b ? { ...players.b } : null,
    },
    nodes: nodes.slice(0, MAX_CARRIED),
  };
}

// Only the first update of a carried room may set the base.
function loadCarry(state, carried) {
  if (state.base || state.referee || !carried || carried.kind !== "carry") return state;
  if (typeof carried.referee === "string") {
    try {
      const payload = JSON.parse(carried.referee);
      if (payload && payload.kind === "board") state.referee = refereeBoard(payload, 0);
    } catch (_) {}
    return state;
  }
  const a = carriedPlayer(carried.players?.a);
  const b = carriedPlayer(carried.players?.b);
  state.base = {
    round: roundOf(carried.round) ?? 0,
    players: a && b && a.addr !== b.addr ? { a, b } : null,
  };
  for (const raw of Array.isArray(carried.nodes) ? carried.nodes.slice(0, MAX_CARRIED) : []) {
    if (!raw || typeof raw !== "object") continue;
    const op = opId(raw.op);
    const by = opId(raw.by);
    if (!op || !by || state.ops[op]) continue;
    const node = {
      op,
      kind: raw.kind,
      by,
      byName: stringOrEmpty(raw.byName).slice(0, 80),
      at: numberOrZero(raw.at),
      sequence: numberOrZero(raw.sequence),
      provisional: false,
      round: state.base.round,
    };
    if (raw.kind === "move") {
      if (!validUci(raw.uci)) continue;
      node.uci = raw.uci;
      node.prev = opId(raw.prev);
      node.roster = [];
    } else if (raw.kind === "resign" || raw.kind === "offer") {
      node.prev = opId(raw.prev);
    } else if (raw.kind === "accept") {
      node.prev = opId(raw.prev);
      node.offer = opId(raw.offer);
      if (!node.offer) continue;
    } else if (raw.kind !== "rematch") {
      continue;
    }
    store(state, node);
  }
  return state;
}

// ---------------------------------------------------------------------------
// Deriving the game.

const START = fromFen(START_FEN);
const START_UCI = new Set(legalMoves(START).map(moveUci));

// The first claim for a colour wins. A claim whose author had already seen
// another claim for the same colour came later; concurrent claims are ordered
// by verified sender and sequence.
function claimWinner(claims) {
  if (claims.length === 0) return null;
  const ids = new Set(claims.map((claim) => claim.op));
  const first = claims.filter(
    (claim) => !claim.seen.some((seen) => seen !== claim.op && ids.has(seen)),
  );
  return [...(first.length > 0 ? first : claims)].sort(compareNode)[0];
}

const asPlayer = (sit) => (sit ? { addr: sit.by, name: sit.byName, sit: sit.op } : null);

// The players of round 0's orientation (`a` plays White in even rounds). The
// first move pins them: it names the two seat claims its author played with,
// so a claim that arrives later is a spectator.
function playersOf(state) {
  if (state.base?.players) {
    return { a: state.base.players.a, b: state.base.players.b, root: null };
  }
  const sits = state.sits;
  const roots = (state.base ? [] : Object.values(state.rounds[0]?.moves ?? {})).filter((move) => {
    if (move.prev !== null || move.roster.length !== 2 || !START_UCI.has(move.uci)) return false;
    const white = sits[move.roster[0]];
    const black = sits[move.roster[1]];
    return (
      white?.color === "w" &&
      black?.color === "b" &&
      white.by !== black.by &&
      move.by === white.by
    );
  });
  const all = Object.values(sits);
  const white = claimWinner(all.filter((sit) => sit.color === "w"));
  if (roots.length > 0) {
    // Concurrent claimants may both open; the claim winner's opening counts.
    const eligible = roots.filter((move) => move.by === white?.by);
    const root = (eligible.length > 0 ? eligible : roots).sort(compareNode)[0];
    return {
      a: asPlayer(sits[root.roster[0]]),
      b: asPlayer(sits[root.roster[1]]),
      root,
    };
  }
  const black = claimWinner(
    all.filter((sit) => sit.color === "b" && sit.by !== white?.by),
  );
  return { a: asPlayer(white), b: asPlayer(black), root: null };
}

function seatsFor(players, round) {
  return round % 2 === 0 ? { w: players.a, b: players.b } : { w: players.b, b: players.a };
}

function colorOfAddr(seats, addr) {
  if (seats.w?.addr === addr) return "w";
  if (seats.b?.addr === addr) return "b";
  return null;
}

const roundCache = new WeakMap();

function emptyRound(round, seats) {
  const game = newGame();
  return { round, seats, game, chain: [], head: null, result: null, offers: { w: null, b: null }, votes: [] };
}

function playRound(state, round, players) {
  const seats = seatsFor(players, round);
  const bucket = state.rounds[round];
  if (!seats.w || !seats.b || !bucket) return emptyRound(round, seats);
  const key = `${bucket.rev}|${seats.w.addr}|${seats.b.addr}|${players.root?.op ?? ""}`;
  const cached = roundCache.get(bucket);
  if (cached && cached.key === key) return cached.value;

  // The chain: from each position the first legal move by the side to move.
  const children = new Map();
  for (const move of Object.values(bucket.moves)) {
    if (!children.has(move.prev)) children.set(move.prev, []);
    children.get(move.prev).push(move);
  }
  for (const list of children.values()) list.sort(compareNode);
  const pinnedRoot = round === 0 && !state.base ? players.root : null;
  let game = newGame();
  const chain = [];
  const plyOf = new Map([[null, 0]]);
  let prev = null;
  while (!game.result) {
    const mover = game.position.turn === "w" ? seats.w.addr : seats.b.addr;
    const next = (children.get(prev) ?? []).find(
      (move) =>
        move.by === mover &&
        !plyOf.has(move.op) &&
        (prev !== null || !pinnedRoot || move === pinnedRoot) &&
        game.legalUci.has(move.uci),
    );
    if (!next) break;
    playUci(game, next.uci);
    chain.push(next);
    plyOf.set(next.op, chain.length);
    prev = next.op;
  }

  const moverAt = (ply) => (ply % 2 === 0 ? "w" : "b");
  // An event's place: right after the move it names.
  const placeOf = (node) => (plyOf.has(node.prev) ? plyOf.get(node.prev) : null);
  const events = Object.values(bucket.events).sort(compareNode);
  const terminals = [];
  for (const event of events) {
    const color = colorOfAddr(seats, event.by);
    if (!color) continue;
    if (event.kind === "resign") {
      const ply = placeOf(event) ?? chain.length;
      terminals.push({ ply, node: event, result: { kind: "resign", winner: opposite(color) } });
    } else if (event.kind === "accept") {
      const offer = bucket.events[event.offer];
      if (!offer || offer.kind !== "offer" || colorOfAddr(seats, offer.by) !== opposite(color)) continue;
      const offered = placeOf(offer);
      const accepted = placeOf(event);
      if (offered === null || accepted === null || accepted < offered) continue;
      let declined = false;
      for (let ply = offered; ply < accepted; ply += 1) {
        if (moverAt(ply) === color) declined = true;
      }
      if (declined) continue;
      terminals.push({ ply: accepted, node: event, result: { kind: "agreed", winner: null } });
    }
  }
  terminals.sort((left, right) => left.ply - right.ply || compareNode(left.node, right.node));
  let result = game.result;
  let played = chain;
  const terminal = terminals[0];
  if (terminal && !(game.result && terminal.ply >= chain.length)) {
    played = chain.slice(0, terminal.ply);
    if (played.length < chain.length) {
      game = newGame();
      for (const move of played) playUci(game, move.uci);
    }
    result = terminal.result;
  }

  const offers = { w: null, b: null };
  if (!result) {
    for (const event of events) {
      if (event.kind !== "offer") continue;
      const color = colorOfAddr(seats, event.by);
      const ply = placeOf(event);
      if (!color || ply === null) continue;
      // An offer stands until the other side moves.
      const after = played.length - ply;
      const standing = after === 0 || (after === 1 && moverAt(ply) === color);
      if (standing && !offers[color]) offers[color] = event.op;
    }
  }
  const voters = new Set(
    Object.values(bucket.votes)
      .map((vote) => vote.by)
      .filter((addr) => addr === seats.w.addr || addr === seats.b.addr),
  );
  const value = {
    round,
    seats,
    game,
    chain: played,
    head: played.length > 0 ? played[played.length - 1].op : null,
    result,
    offers,
    votes: [...voters].sort(),
  };
  roundCache.set(bucket, { key, value });
  return value;
}

function view(mode, round, seats, game, result, extra) {
  const last = game.history[game.history.length - 1] ?? null;
  const seated = Boolean(seats.w && seats.b);
  const open = mode === "referee" ? extra.ready && seated && !result : seated && !result;
  return {
    mode,
    ready: extra.ready,
    round,
    seats,
    position: game.position,
    fen: toFen(game.position),
    history: game.history.map((entry) => entry.san),
    moves: game.history.map((entry) => entry.uci),
    lastMove: last ? { from: last.from, to: last.to } : null,
    turn: game.position.turn,
    turnAddr: open ? seats[game.position.turn].addr : null,
    legal: open ? game.legal : [],
    active: open,
    check: inCheck(game.position),
    result,
    offers: extra.offers,
    votes: extra.votes,
    head: extra.head,
    started: extra.started,
  };
}

function deriveReferee(board) {
  const game = newGame();
  for (const uci of board.moves) {
    if (!playUci(game, uci)) break;
  }
  const seat = (color) =>
    board.seats[color] ? { addr: board.seats[color], name: board.names[color], sit: "" } : null;
  const seats = { w: seat("w"), b: seat("b") };
  const result = board.result ?? game.result;
  return view("referee", board.round, seats, game, result, {
    ready: true,
    offers: {
      w: !result && board.offer === "w" ? "referee" : null,
      b: !result && board.offer === "b" ? "referee" : null,
    },
    votes: board.votes,
    head: null,
    started: game.history.length > 0 || board.round > 0,
  });
}

export function derive(state) {
  if (state.referee) return deriveReferee(state.referee);
  const players = playersOf(state);
  let round = state.base?.round ?? 0;
  let played;
  for (;;) {
    played = playRound(state, round, players);
    if (!played.result || round >= MAX_ROUND || played.votes.length < 2) break;
    round += 1;
  }
  return view("p2p", round, played.seats, played.game, played.result, {
    ready: true,
    offers: played.offers,
    votes: played.votes,
    head: played.head,
    started: Boolean(players.root) || Boolean(state.base) || round > 0,
  });
}

export function seatOf(game, addr) {
  return colorOfAddr(game.seats, addr);
}

export function hasVoted(game, addr) {
  return game.votes.includes(addr);
}

// ---------------------------------------------------------------------------
// Creating operations. Each returns null when the action is not allowed now.

function stamp(kind, identity, now, fields) {
  return {
    v: VERSION,
    type: kind,
    kind,
    ...fields,
    by: identity.addr,
    byName: identity.name,
    at: now,
    op: newOpId(identity, now),
  };
}

export function createSit(game, state, color, identity, now = Date.now()) {
  if (color !== "w" && color !== "b") return null;
  if (game.seats[color] || seatOf(game, identity.addr)) return null;
  if (game.mode === "referee") {
    if (game.started) return null;
    return { v: VERSION, type: "join", kind: "join", color };
  }
  if (game.started || game.round !== 0) return null;
  const seen = Object.values(state.sits)
    .filter((sit) => sit.color === color)
    .map((sit) => sit.op)
    .slice(0, 32);
  return stamp("sit", identity, now, { color, seen });
}

export function createMove(game, uci, identity, now = Date.now()) {
  if (!game.active || game.turnAddr !== identity.addr) return null;
  if (!game.legal.some((move) => moveUci(move) === uci)) return null;
  if (game.mode === "referee") {
    return { v: VERSION, type: "move", kind: "move", uci, round: game.round, ply: game.moves.length };
  }
  const roster = game.head === null ? [game.seats.w.sit, game.seats.b.sit] : [];
  return stamp("move", identity, now, { round: game.round, prev: game.head, uci, roster });
}

export function createResign(game, identity, now = Date.now()) {
  if (!game.active || !seatOf(game, identity.addr)) return null;
  if (game.mode === "referee") return { v: VERSION, type: "resign", kind: "resign", round: game.round };
  return stamp("resign", identity, now, { round: game.round, prev: game.head });
}

export function createDrawOffer(game, identity, now = Date.now()) {
  const color = seatOf(game, identity.addr);
  if (!game.active || !color || game.offers[color]) return null;
  if (game.mode === "referee") return { v: VERSION, type: "offer", kind: "offer", round: game.round };
  return stamp("offer", identity, now, { round: game.round, prev: game.head });
}

export function createDrawAccept(game, identity, now = Date.now()) {
  const color = seatOf(game, identity.addr);
  if (!game.active || !color) return null;
  const offer = game.offers[opposite(color)];
  if (!offer) return null;
  if (game.mode === "referee") return { v: VERSION, type: "accept", kind: "accept", round: game.round };
  return stamp("accept", identity, now, { round: game.round, prev: game.head, offer });
}

export function createRematch(game, identity, now = Date.now()) {
  if (!game.result || !seatOf(game, identity.addr) || hasVoted(game, identity.addr)) return null;
  if (game.mode === "referee") return { v: VERSION, type: "rematch", kind: "rematch", round: game.round };
  return stamp("rematch", identity, now, { round: game.round });
}
