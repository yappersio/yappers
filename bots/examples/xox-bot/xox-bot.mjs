#!/usr/bin/env node
// /xox — post xox-arena and referee every game; the bot takes the other seat.
//
// Seats and published state use the players' per-instance keyed addresses
// (`sender_addr`, the page's `webxdc.selfAddr`). Raw account ids stay only in
// this bot's sealed bookkeeping.

import { createBot } from "../../sdk-js/yappers-bot.mjs";

const bot = createBot();
const games = new Map();

const command = {
  name: "xox",
  description: "Start a game of XOX; the bot referees and can play",
  options: [
    {
      name: "opponent",
      description: "The member to play against; leave it to play the bot",
      type: "user",
    },
  ],
};

bot.on("hello", async () => {
  await bot.registerCommands([command]);
  await resume();
});

bot.on("command", async (event) => {
  if (event.name !== "xox") return;
  const opponent = event.options?.opponent;
  try {
    const sent = await bot.sendYapp({
      space: event.space,
      channel: event.channel,
      yapp: "package:xox-arena.xdc",
      title: "XOX Arena",
    });
    const record = await game(
      event.space,
      event.channel,
      sent,
      typeof opponent === "string" ? opponent : null,
      event.invoker?.account ?? null
    );
    await bot.reply(
      event,
      record.opponent_account
        ? "XOX is ready. Each player joins in the card; the bot referees."
        : "XOX is ready. Join in the card to play the bot."
    );
  } catch (error) {
    if (error.code === "rate_limited") return;
    await bot.reply(event, `XOX could not start (${error.code}).`);
  }
});

async function resume() {
  for (const key of await keys("xox:")) {
    if (key.split(":").length !== 2) continue;
    const record = await bot.kv.get(key);
    if (!record || record.v !== 1 || typeof record.instance !== "string") continue;
    games.set(record.instance, record);
    register(record);
  }
}

async function game(space, channel, sent, opponentAccount, invokerAccount) {
  const existing = games.get(sent.instance);
  if (existing) return existing;
  const record = {
    v: 1,
    instance: sent.instance,
    space,
    channel,
    message_id: sent.message_id ?? null,
    self_addr: sent.self_addr ?? null,
    board: Array(9).fill(null),
    seats: {
      x: null,
      o: opponentAccount ? null : sent.self_addr ?? null,
    },
    turn: "x",
    result: null,
    round: 0,
    // Private: the accounts a challenge names, never published.
    opponent_account: opponentAccount,
    invoker_account: invokerAccount,
    last_serial: 0,
    updated_at: Date.now(),
  };
  games.set(record.instance, record);
  await save(record);
  // Handlers first: a join may arrive as soon as the first board is out.
  register(record);
  await publish(record);
  return record;
}

function register(record) {
  bot.yapp(record.instance).on("join", (payload, update) =>
    joined(record, update)
  );
  bot.yapp(record.instance).on("move", (payload, update) =>
    moved(record, payload, update)
  );
}

async function joined(record, update) {
  const account = update.sender;
  const addr = update.sender_addr;
  if (typeof account !== "string" || typeof addr !== "string" || !addr) return;
  record.last_serial = Math.max(record.last_serial, update.serial ?? 0);
  if (record.opponent_account) {
    if (account === record.opponent_account && !record.seats.x) record.seats.x = addr;
    if (account === record.invoker_account && !record.seats.o) record.seats.o = addr;
  } else if (!record.seats.x && account !== bot.account) {
    record.seats.x = addr;
  }
  await save(record);
  await publish(record);
}

async function moved(record, payload, update) {
  if (!record || record.result) return;
  record.last_serial = Math.max(record.last_serial, update.serial ?? 0);
  const addr = update.sender_addr;
  if (typeof addr !== "string" || addr !== record.seats[record.turn]) {
    await save(record);
    return;
  }
  const cell = payload?.cell;
  const round = payload?.round;
  if (!Number.isInteger(cell) || cell < 0 || cell > 8 || record.board[cell]) {
    await save(record);
    return;
  }
  if (Number.isInteger(round) && round !== record.round) {
    await save(record);
    return;
  }
  record.board[cell] = record.turn;
  record.turn = record.turn === "x" ? "o" : "x";
  record.result = winnerOf(record.board);
  if (!record.result && record.turn === "o" && record.seats.o === record.self_addr) {
    botMove(record);
  }
  await save(record);
  await publish(record);
}

function botMove(record) {
  if (record.result || record.turn !== "o") return;
  const empty = record.board
    .map((cell, index) => (cell ? -1 : index))
    .filter((index) => index >= 0);
  if (empty.length === 0) return;
  const pick =
    winningCell(record.board, "o") ??
    winningCell(record.board, "x") ??
    (record.board[4] === null
      ? 4
      : empty.find((cell) => [0, 2, 6, 8].includes(cell)) ?? empty[0]);
  record.board[pick] = "o";
  record.turn = "x";
  record.result = winnerOf(record.board);
}

function winningCell(board, mark) {
  for (const [a, b, c] of LINES) {
    const line = [board[a], board[b], board[c]];
    if (line.filter((cell) => cell === mark).length === 2 && line.includes(null)) {
      return [a, b, c][line.indexOf(null)];
    }
  }
  return null;
}

function winnerOf(board) {
  for (const [a, b, c] of LINES) {
    if (board[a] && board[a] === board[b] && board[a] === board[c]) return board[a];
  }
  return board.every(Boolean) ? "draw" : null;
}

async function publish(record) {
  record.updated_at = Date.now();
  await save(record);
  await bot.updateYapp(record.instance, {
    v: 1,
    type: "board",
    kind: "board",
    board: record.board,
    seats: record.seats,
    turn: record.turn,
    result: record.result,
    round: record.round,
  });
}

async function save(record) {
  await bot.kv.set(key(record.instance), record);
}

async function keys(prefix) {
  const found = [];
  let after;
  for (;;) {
    const page = await bot.kv.list({ prefix, after, limit: 200 });
    found.push(...page.keys);
    if (!page.next) return found;
    after = page.next;
  }
}

const LINES = [
  [0, 1, 2], [3, 4, 5], [6, 7, 8],
  [0, 3, 6], [1, 4, 7], [2, 5, 8],
  [0, 4, 8], [2, 4, 6],
];

function key(instance) {
  return `xox:${instance}`;
}
