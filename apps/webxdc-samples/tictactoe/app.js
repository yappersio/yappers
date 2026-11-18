// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Tic-tac-toe for two players. Joins, moves and rematch votes are operations;
// the board is derived from the host-verified sender metadata and a causal
// chain, so a spectator cannot move and delivery order does not fork the game.

import {
  createJoin,
  createMove,
  createRematch,
  derive,
  displayName,
  hasVoted,
  initialState,
  reduce,
} from "./logic.js";

const COPY = {
  en: {
    title: "Tic-tac-toe",
    subtitle: "Two players, one board. Everyone else watches.",
    you: "You",
    waiting: "Waiting for a second player…",
    watching: "You are watching this game.",
    yourTurn: (symbol) => `Your turn: ${symbol}`,
    turn: (name, symbol) => `${name}'s turn: ${symbol}`,
    won: (name, symbol) => `${name} wins as ${symbol}.`,
    draw: "It's a draw.",
    invalid: "The game stopped: an invalid move was received.",
    legend: (x, o) => `X ${x} · O ${o}`,
    rematch: "Rematch",
    rematchWaiting: "Waiting for the other player…",
    rematchVoted: "Your rematch vote is in.",
    cell: (row, column, value) =>
      `Row ${row}, column ${column}: ${value || "empty"}`,
    readOnly: "This chat is read only here.",
    sendFailed: "That move could not be sent. Try again.",
    preview: "Preview — open this app in Yappers to play with someone.",
    joinLabel: "Join game",
  },
  tr: {
    title: "XOX",
    subtitle: "İki oyuncu, tek tahta. Herkes izler.",
    you: "Sen",
    waiting: "İkinci oyuncu bekleniyor…",
    watching: "Bu oyunu izliyorsun.",
    yourTurn: (symbol) => `Sıra sende: ${symbol}`,
    turn: (name, symbol) => `Sıra ${name}: ${symbol}`,
    won: (name, symbol) => `${name} ${symbol} olarak kazandı.`,
    draw: "Berabere.",
    invalid: "Oyun durdu: geçersiz bir hamle geldi.",
    legend: (x, o) => `X ${x} · O ${o}`,
    rematch: "Yeniden oyna",
    rematchWaiting: "Diğer oyuncu bekleniyor…",
    rematchVoted: "Yeniden oynama oyun kaydedildi.",
    cell: (row, column, value) =>
      `${row}. satır, ${column}. sütun: ${value || "boş"}`,
    readOnly: "Bu sohbet burada salt okunur.",
    sendFailed: "Bu hamle gönderilemedi. Tekrar dene.",
    preview: "Önizleme — biriyle oynamak için bu uygulamayı Yappers'ta aç.",
    joinLabel: "Oyuna katıl",
  },
};

const locale = (navigator.language || "en").toLowerCase().startsWith("tr") ? "tr" : "en";
const text = COPY[locale];
const live = Boolean(window.webxdc);
const host = window.webxdc ?? previewHost();

document.documentElement.lang = locale;
document.title = text.title;

const identity = {
  addr: host.selfAddr || "local",
  name: host.selfName || text.you,
};
const canWrite = host.yappers ? host.yappers.canWrite !== false : true;

let state = initialState();
if (!live) seedPreview();

const title = document.getElementById("title");
const subtitle = document.getElementById("subtitle");
const preview = document.getElementById("preview");
const status = document.getElementById("status");
const legend = document.getElementById("legend");
const boardNode = document.getElementById("board");
const rematch = document.getElementById("rematch");

title.textContent = text.title;
subtitle.textContent = text.subtitle;
preview.textContent = text.preview;
preview.hidden = live;
rematch.textContent = text.rematch;

function element(tag, className, content) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (content !== undefined) node.textContent = content;
  return node;
}

function joinIfNeeded() {
  if (!live || !canWrite) return;
  const joined = Object.values(state.joins).some((join) => join.by === identity.addr);
  if (!joined) send(createJoin(identity, state));
}

function render() {
  const game = derive(state);
  const x = game.players[0] ? displayName(game.players[0].name, game.players[0].addr) : "—";
  const o = game.players[1] ? displayName(game.players[1].name, game.players[1].addr) : "—";
  legend.textContent = text.legend(x, o);

  const selfIsPlayer = game.players.some((player) => player.addr === identity.addr);
  if (!canWrite) {
    status.textContent = text.readOnly;
  } else if (game.invalid) {
    status.textContent = text.invalid;
  } else if (game.winner) {
    const winner = game.players[game.winner === "X" ? 0 : 1];
    status.textContent = text.won(
      winner ? displayName(winner.name, winner.addr) : game.winner,
      game.winner,
    );
  } else if (game.draw) {
    status.textContent = text.draw;
  } else if (game.players.length < 2) {
    status.textContent = selfIsPlayer ? text.waiting : text.watching;
  } else if (!selfIsPlayer) {
    status.textContent = text.watching;
  } else if (game.nextAddr === identity.addr) {
    status.textContent = text.yourTurn(game.played % 2 === 0 ? "X" : "O");
  } else {
    const next = game.players[game.played % 2];
    status.textContent = text.turn(
      displayName(next.name, next.addr),
      game.played % 2 === 0 ? "X" : "O",
    );
  }

  const playable =
    canWrite && game.active && game.nextAddr === identity.addr;
  boardNode.replaceChildren(
    ...game.board.map((value, cell) => {
      const button = element("button", "cell", value ?? "");
      button.type = "button";
      button.disabled = !playable || Boolean(value);
      if (value) button.classList.add(value === "X" ? "x" : "o");
      button.setAttribute(
        "aria-label",
        text.cell(Math.floor(cell / 3) + 1, (cell % 3) + 1, value),
      );
      button.addEventListener("click", () => {
        const move = createMove(game, cell, identity);
        if (move) send(move);
      });
      return button;
    }),
  );

  const finished = Boolean(game.winner || game.draw || game.invalid);
  rematch.hidden = !finished || game.players.length < 2;
  const voted = hasVoted(state, game.round, identity.addr);
  rematch.disabled = !canWrite || !selfIsPlayer || voted;
  rematch.textContent = voted ? text.rematchWaiting : text.rematch;
}

function send(operation) {
  if (!canWrite) return;
  state = reduce(state, {
    payload: operation,
    yappers: { sender: { addr: identity.addr } },
  });
  render();
  try {
    host.sendUpdate(operation, `${identity.name} · ${text.title}`);
  } catch (_) {
    status.textContent = text.sendFailed;
  }
}

rematch.addEventListener("click", () => {
  const vote = createRematch(derive(state), state, identity);
  if (vote) send(vote);
});

// A host's per-sender sequence is monotonic in arrival order; an older replay
// from the same sender is dropped before it can move the game backwards.
const lastSequence = new Map();
host.setUpdateListener((update) => {
  const sender = update?.yappers?.sender;
  if (sender?.addr && typeof update.yappers.sequence === "number") {
    const previous = lastSequence.get(sender.addr) ?? -1;
    if (update.yappers.sequence <= previous) return;
    lastSequence.set(sender.addr, update.yappers.sequence);
  }
  state = reduce(state, update);
  render();
});

render();
setTimeout(joinIfNeeded, 0);

function previewHost() {
  return {
    selfAddr: "preview-you",
    selfName: "",
    yappers: { api: 1, context: "dm", canWrite: true },
    sendUpdate() {},
    setUpdateListener() {
      return Promise.resolve();
    },
  };
}

function seedPreview() {
  const now = Date.now() - 120_000;
  const ada = { addr: "preview-ada", name: "Ada" };
  const you = { addr: identity.addr, name: identity.name };
  let joins = initialState();
  joins = reduce(joins, {
    payload: createJoin(you, joins, now),
    yappers: { sender: { addr: you.addr } },
  });
  joins = reduce(joins, {
    payload: createJoin(ada, joins, now + 1),
    yappers: { sender: { addr: ada.addr } },
  });
  state = joins;
  for (const [index, [addr, cell]] of [
    [you.addr, 0],
    [ada.addr, 1],
    [you.addr, 4],
    [ada.addr, 2],
  ].entries()) {
    const game = derive(state);
    const move = {
      v: 1,
      kind: "move",
      round: game.round,
      prev: game.head,
      cell,
      by: addr,
      byName: addr === you.addr ? you.name : ada.name,
      at: now + 2 + index,
      op: `preview-move-${index}`,
    };
    state = reduce(state, { payload: move, yappers: { sender: { addr } } });
  }
}
