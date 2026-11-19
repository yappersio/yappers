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
  const first = createJoin(ada, 1_000);
  state = deliver(state, first, ada);
  const second = createJoin(emre, 1_001);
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
  const first = createJoin(ada, 1_000);
  const second = createJoin(emre, 1_001);
  // Each peer joined before hearing the other; the verified sender and
  // sequence, not a payload predecessor, decide the roster.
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
  assert.ok(!game.invalid);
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
  // Emre delivers a move that claims Ada wrote it. The host metadata says Emre,
  // so it is a wrong-turn root and is ignored, not allowed to freeze the game.
  state = deliver(state, forged, emre);
  const game = derive(state);
  assert.ok(!game.invalid);
  assert.equal(game.board[0], null);
  assert.equal(game.nextAddr, ada.addr);
});

test("an out-of-turn second move is skipped instead of stopping the game", () => {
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
  assert.ok(!game.invalid);
  assert.equal(game.board[0], "X");
  assert.equal(game.board[4], null);
  assert.equal(game.nextAddr, emre.addr);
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
  const voted = deliver(structuredClone(state), adaVote, ada);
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

test("a later root join with an early at cannot displace a player", () => {
  let state = initialState();
  state = deliver(state, createJoin(ada, 1_000), ada);
  state = deliver(state, createJoin(emre, 1_001), emre);
  const zoeRoot = {
    v: 1,
    kind: "join",
    prev: null,
    at: 1,
    op: "zoe-root",
  };
  state = deliver(state, zoeRoot, zoe);
  assert.deepEqual(
    derive(state).players.map((player) => player.addr),
    ["ada", "emre"],
  );
});

test("a later root move with an early at cannot truncate the board", () => {
  const { state: joinedState } = joined();
  const first = createMove(derive(joinedState), 0, ada, 2_000);
  assert.ok(first);
  let state = deliver(joinedState, first, ada);
  const lateRoot = {
    v: 1,
    kind: "move",
    round: 0,
    prev: null,
    cell: 4,
    by: ada.addr,
    byName: ada.name,
    at: 0,
    op: "ada-root-2",
  };
  state = deliver(state, lateRoot, ada);
  const game = derive(state);
  assert.equal(game.board[0], "X");
  assert.equal(game.board[4], null);
  assert.equal(game.played, 1);
});

test("an out-of-turn child is skipped instead of freezing the game", () => {
  const { state: joinedState } = joined();
  const first = createMove(derive(joinedState), 0, ada, 2_000);
  assert.ok(first);
  let state = deliver(joinedState, first, ada);
  const outOfTurn = {
    v: 1,
    kind: "move",
    round: 0,
    prev: first.op,
    cell: 4,
    by: ada.addr,
    byName: ada.name,
    at: 0,
    op: "ada-second",
  };
  state = deliver(state, outOfTurn, ada);
  const game = derive(state);
  assert.ok(!game.invalid, "the wrong-turn sibling must not freeze the game");
  assert.equal(game.board[0], "X");
  assert.equal(game.nextAddr, emre.addr);
  const reply = createMove(derive(state), 3, emre, 2_001);
  assert.ok(reply, "the opponent can still play");
  state = deliver(state, reply, emre);
  assert.equal(derive(state).board[3], "O");
});

test("the roster freezes at the first move and ignores a later join", () => {
  const { state: joinedState } = joined();
  const first = createMove(derive(joinedState), 0, ada, 2_000);
  assert.ok(first);
  let state = deliver(joinedState, first, ada);
  const earlyJoiner = { addr: "aaa", name: "Zoe" };
  const late = {
    v: 1,
    kind: "join",
    prev: null,
    at: 1,
    op: "late-join",
  };
  state = deliver(state, late, earlyJoiner);
  const game = derive(state);
  assert.deepEqual(
    game.players.map((player) => player.addr),
    ["ada", "emre"],
  );
  assert.equal(game.board[0], "X");
});

test("a claimed name is shown beside the verified address", async () => {
  const host = new FakePeer("peer", "Peer");
  const app = await loadApp("../tictactoe/app.js", host);
  const mallory = { addr: "mallory0123456789", name: "Ada" };
  let state = initialState();
  const first = createJoin(mallory, 1_000);
  state = deliver(state, first, mallory);
  const second = createJoin(emre, 1_001);
  state = deliver(state, second, emre);
  host.receive(first, mallory, { sequence: 1 });
  host.receive(second, emre, { sequence: 1 });
  app.flushFrames();
  assert.equal(displayName("Ada", "mallory0123456789"), "Ada (mallory0)");
  assert.match(nodeText(app.document.getElementById("legend")), /Ada \(mallory0\)/);
  app.restore();
});

test("a refused send leaves the board unchanged and can be retried", async () => {
  const host = new FakePeer("ada", "Ada");
  const app = await loadApp("../tictactoe/app.js", host);
  const adaJoin = createJoin(ada, 1_000);
  const emreJoin = createJoin(emre, 1_001);
  host.receive(adaJoin, ada, { sequence: 1 });
  host.receive(emreJoin, emre, { sequence: 1 });
  app.flushFrames();
  const board = app.document.getElementById("board");
  const deliverUpdate = host.sendUpdate.bind(host);
  host.sendUpdate = () => {
    throw new Error("webxdc sendUpdate queue is full");
  };
  board.children[0].emit("click");
  app.flushFrames();
  assert.equal(nodeText(board.children[0]), "");
  assert.equal(
    app.document.getElementById("status").textContent,
    "That move could not be sent. Try again.",
  );
  host.sendUpdate = deliverUpdate;
  board.children[0].emit("click");
  app.flushFrames();
  assert.equal(nodeText(board.children[0]), "X");
  app.restore();
});

test("ten thousand joins replay in linear time", () => {
  const start = performance.now();
  let state = initialState();
  for (let index = 0; index < 10_000; index += 1) {
    const payload = createJoin(ada, 1_000 + index);
    state = reduce(state, {
      payload,
      yappers: { sender: { addr: ada.addr }, sequence: index + 1 },
    });
  }
  const elapsed = performance.now() - start;
  assert.equal(Object.keys(state.joins).length, 10_000);
  assert.ok(elapsed < 2_000, `10,000 joins took ${elapsed.toFixed(0)} ms`);
});

test("the app paints a replay once, not once per update", async () => {
  const host = new FakePeer("peer", "Peer");
  const app = await loadApp("../tictactoe/app.js", host);
  const board = app.document.getElementById("board");
  let paints = 0;
  const paint = board.replaceChildren.bind(board);
  board.replaceChildren = (...children) => {
    paints += 1;
    paint(...children);
  };
  host.receive(createJoin(ada, 1_000), ada, { sequence: 1 });
  host.receive(createJoin(emre, 1_001), emre, { sequence: 1 });
  for (let index = 0; index < 200; index += 1) {
    const junk = {
      v: 1,
      kind: "move",
      round: 0,
      prev: `missing-${index}`,
      cell: index % 9,
      by: ada.addr,
      byName: ada.name,
      at: 2_000 + index,
      op: `junk-${index}`,
      roster: [],
    };
    host.receive(junk, ada, { sequence: index + 2 });
  }
  app.flushFrames();
  assert.equal(board.children.length, 9);
  assert.ok(paints <= 1, `the replay painted ${paints} times`);
  app.restore();
});

test("the app keeps an earlier join that arrives after a newer move from the same sender", async () => {
  const host = new FakePeer("peer", "Peer");
  const app = await loadApp("../tictactoe/app.js", host);
  let state = initialState();
  const adaJoin = createJoin(ada, 1_000);
  state = deliver(state, adaJoin, ada);
  const emreJoin = createJoin(emre, 1_001);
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
