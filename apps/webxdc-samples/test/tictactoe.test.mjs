// MIT License. Copyright (c) 2026 Yappers contributors.

import assert from "node:assert/strict";
import test from "node:test";

import {
  createJoin,
  createMove,
  createRematch,
  derive,
  displayName,
  hasVoted,
  initialState,
  reduce,
} from "../tictactoe/logic.js";
import { loadApp, nodeText } from "./dom.mjs";
import { applyDeliveries, FakePeer, makeUpdate, reverse } from "./host.mjs";

const ada = { addr: "ada", name: "Ada" };
const emre = { addr: "emre", name: "Emre" };
const zoe = { addr: "zoe", name: "Zoe" };

function deliver(state, payload, from, index = 0) {
  return reduce(state, makeUpdate(payload, from, index));
}

function joined() {
  let state = initialState();
  const first = createJoin(ada, state, 1_000);
  state = deliver(state, first, ada);
  const second = createJoin(emre, state, 1_001);
  state = deliver(state, second, emre);
  return { state, first, second };
}

function playMoves() {
  const { state: joinedState, first, second } = joined();
  let state = joinedState;
  const moves = [];
  for (const [person, cell, at] of [
    [ada, 0, 2_000],
    [emre, 3, 2_001],
    [ada, 1, 2_002],
    [emre, 4, 2_003],
    [ada, 2, 2_004],
  ]) {
    const move = createMove(derive(state), cell, person, at);
    assert.ok(move, `move ${cell} by ${person.name} must be legal`);
    state = deliver(state, move, person, at);
    moves.push({ payload: move, from: person });
  }
  return { state, joins: [first, second], moves };
}

test("concurrent joins keep both players in either delivery order", () => {
  const first = createJoin(ada, initialState(), 1_000);
  let second = createJoin(emre, initialState(), 1_001);
  // Both joins name no predecessor: each peer joined before hearing the other.
  assert.equal(first.prev, null);
  assert.equal(second.prev, null);
  const deliveries = [
    { payload: first, from: ada },
    { payload: second, from: emre },
  ];
  const left = applyDeliveries(reduce, initialState(), deliveries);
  const right = applyDeliveries(reduce, initialState(), reverse(deliveries));
  assert.deepEqual(derive(left).players, derive(right).players);
  assert.deepEqual(
    derive(left).players.map((player) => player.addr),
    ["ada", "emre"],
  );
});

test("a completed game converges when delivered in reverse", () => {
  const { state, joins, moves } = playMoves();
  assert.equal(derive(state).winner, "X");
  const deliveries = [
    ...joins.map((payload, index) => ({ payload, from: index === 0 ? ada : emre })),
    ...moves,
  ];
  const reversed = applyDeliveries(reduce, initialState(), reverse(deliveries));
  assert.deepEqual(derive(state).board, derive(reversed).board);
  assert.equal(derive(reversed).winner, "X");
  assert.equal(derive(reversed).played, 5);
});

test("a spectator's move is never played", () => {
  let { state } = joined();
  const spectatorMove = {
    v: 1,
    kind: "move",
    round: 0,
    prev: null,
    cell: 4,
    by: zoe.addr,
    byName: zoe.name,
    at: 1,
    op: "spectator-root",
  };
  state = deliver(state, spectatorMove, zoe);
  const game = derive(state);
  assert.equal(game.board[4], null);
  assert.equal(game.invalid, false);
  assert.equal(game.played, 0);
});

test("the verified sender, not the payload's by field, decides the turn", () => {
  let { state } = joined();
  const forged = {
    v: 1,
    kind: "move",
    round: 0,
    prev: null,
    cell: 0,
    by: ada.addr,
    byName: ada.name,
    at: 2_000,
    op: "forged-first",
  };
  // Emre delivers a move that claims Ada wrote it. The host metadata says Emre.
  state = deliver(state, forged, emre);
  const game = derive(state);
  assert.equal(game.invalid, true, "O moved first; the chain stops");
  assert.equal(game.board[0], null);
});

test("an out-of-turn second move stops the chain", () => {
  let { state } = joined();
  const first = createMove(derive(state), 0, ada, 2_000);
  state = deliver(state, first, ada);
  const second = createMove(derive(state), 4, ada, 2_001);
  assert.equal(second, null, "the helper refuses an out-of-turn move");
  const forged = {
    v: 1,
    kind: "move",
    round: 0,
    prev: first.op,
    cell: 4,
    by: ada.addr,
    byName: ada.name,
    at: 2_001,
    op: "ada-second",
  };
  state = deliver(state, forged, ada);
  const game = derive(state);
  assert.equal(game.invalid, true);
  assert.equal(game.board[0], "X");
  assert.equal(game.board[4], null);
});

test("both rematch votes advance the round in either order", () => {
  const { state } = playMoves();
  const game = derive(state);
  assert.equal(game.winner, "X");
  const adaVote = createRematch(game, state, ada, 3_000);
  const emreVote = createRematch(game, state, emre, 3_001);
  assert.ok(adaVote);
  assert.ok(emreVote);
  assert.equal(createRematch(game, state, zoe, 3_002), null);
  const voted = deliver(state, adaVote, ada);
  assert.equal(
    createRematch(derive(voted), voted, ada, 3_003),
    null,
    "one vote per player per round",
  );

  const deliveries = [
    { payload: adaVote, from: ada },
    { payload: emreVote, from: emre },
  ];
  const left = applyDeliveries(reduce, state, deliveries);
  const right = applyDeliveries(reduce, state, reverse(deliveries));
  assert.equal(derive(left).round, 1);
  assert.equal(derive(right).round, 1);
  assert.deepEqual(derive(left).board, Array(9).fill(null));
  assert.equal(hasVoted(left, 1, ada.addr), false);
});

test("only the two players can move and vote", () => {
  const { state } = joined();
  assert.equal(createMove(derive(state), 0, zoe, 2_000), null);
  assert.equal(createMove(derive(state), 0, emre, 2_000), null, "O cannot move first");
  assert.ok(createMove(derive(state), 0, ada, 2_000));
  assert.equal(displayName("", "abcdefghij"), "abcdefgh");
});

test("a claimed name is shown beside the verified address", async () => {
  const host = new FakePeer("peer", "Peer");
  const app = await loadApp("../tictactoe/app.js", host);
  const mallory = { addr: "mallory0123456789", name: "Ada" };
  let state = initialState();
  const first = createJoin(mallory, state, 1_000);
  state = deliver(state, first, mallory);
  const second = createJoin(emre, state, 1_001);
  state = deliver(state, second, emre);
  host.receive(first, mallory, { sequence: 1 });
  host.receive(second, emre, { sequence: 1 });
  app.flushFrames();
  assert.equal(displayName("Ada", "mallory0123456789"), "Ada (mallory0)");
  assert.match(nodeText(app.document.getElementById("legend")), /Ada \(mallory0\)/);
  app.restore();
});

test("the app keeps an earlier join that arrives after a newer move from the same sender", async () => {
  const host = new FakePeer("peer", "Peer");
  const app = await loadApp("../tictactoe/app.js", host);
  let state = initialState();
  const adaJoin = createJoin(ada, state, 1_000);
  state = deliver(state, adaJoin, ada);
  const emreJoin = createJoin(emre, state, 1_001);
  state = deliver(state, emreJoin, emre);
  const adaMove = createMove(derive(state), 0, ada, 2_000);
  assert.ok(adaMove);
  // Ada authored join sequence 1 and move sequence 2, but the move arrives first.
  host.receive(adaMove, ada, { sequence: 2 });
  host.receive(adaJoin, ada, { sequence: 1 });
  host.receive(emreJoin, emre, { sequence: 1 });
  app.flushFrames();
  const board = app.document.getElementById("board");
  assert.equal(nodeText(board.children[0]), "X");
  assert.match(nodeText(app.document.getElementById("legend")), /Ada/);
  app.restore();
});
