#!/usr/bin/env node
// /xox — post xox-arena and referee every game; the bot takes the other seat.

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
      sent.instance,
      sent.message_id ?? null,
      typeof opponent === "string" ? opponent : null,
      event.invoker?.account
    );
    await bot.reply(
      event,
      record.opponent ? "XOX is ready. You are X against the bot." : "XOX is ready. Join in the card."
    );
  } catch (error) {
    if (error.code === "rate_limited") return;
    await bot.reply(event, `XOX could not start (${error.code}).`);
  }
});

async function game(space, channel, instance, messageId, opponent, invoker) {
  const existing = games.get(instance);
  if (existing) return existing;
  const botAddress = bot.account;
  const withOpponent = Boolean(opponent);
  const record = {
    v: 1,
    instance,
    space,
    channel,
    message_id: messageId,
    board: Array(9).fill(null),
    seats: {
      x: withOpponent ? opponent : null,
      o: withOpponent ? (invoker ?? botAddress) : botAddress,
    },
    turn: "x",
    result: null,
    round: 0,
    opponent: withOpponent,
    updated_at: Date.now(),
  };
  games.set(instance, record);
  await bot.kv.set(key(instance), record);
  bot.yapp(instance).on("join", (payload, update) => joined(instance, update));
  bot.yapp(instance).on("move", (payload, update) => moved(instance, payload, update));
  // A member who asked for the bot can start at once; otherwise waits for a join.
  if (record.seats.x) {
    if (invoker && record.seats.x === invoker) record.seats.x = invoker;
    await publish(record);
  } else {
    await publish(record);
  }
  return record;
}

async function joined(instance, update) {
  const record = games.get(instance);
  if (!record || record.seats.x || record.opponent) return;
  const sender = update.sender;
  if (typeof sender !== "string" || !sender || sender === record.seats.o) return;
  record.seats.x = sender;
  await publish(record);
}

async function moved(instance, payload, update) {
  const record = games.get(instance);
  if (!record || record.result) return;
  const sender = update.sender;
  if (typeof sender !== "string" || sender !== record.seats[record.turn]) return;
  const cell = payload?.cell;
  const round = payload?.round;
  if (!Number.isInteger(cell) || cell < 0 || cell > 8 || record.board[cell]) return;
  if (Number.isInteger(round) && round !== record.round) return;
  record.board[cell] = record.turn;
  record.turn = record.turn === "x" ? "o" : "x";
  record.result = winnerOf(record.board);
  if (!record.result && record.turn === "o" && record.seats.o === bot.account) {
    botMove(record);
  }
  await publish(record);
}

function botMove(record) {
  if (record.result || record.turn !== "o") return;
  const empty = record.board.map((cell, index) => (cell ? -1 : index)).filter((index) => index >= 0);
  if (empty.length === 0) return;
  // Finish a line, block one, take the centre, then a corner before a side.
  const pick =
    winningCell(record.board, "o") ??
    winningCell(record.board, "x") ??
    (record.board[4] === null ? 4 : empty.find((cell) => [0, 2, 6, 8].includes(cell)) ?? empty[0]);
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
  await bot.kv.set(key(record.instance), record);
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

const LINES = [
  [0, 1, 2], [3, 4, 5], [6, 7, 8],
  [0, 3, 6], [1, 4, 7], [2, 5, 8],
  [0, 4, 8], [2, 4, 6],
];

function key(instance) {
  return `xox:${instance}`;
}
