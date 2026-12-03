#!/usr/bin/env node
// /chess — post the chess Yapp and referee every game; the bot can take Black.
//
// Seats and published state use the players' per-instance keyed addresses
// (`sender_addr`, the page's `webxdc.selfAddr`). Raw account ids stay only in
// this bot's sealed bookkeeping. Every move is checked with the same rules the
// page replays (chess-rules.mjs).

import { createBot } from "../../sdk-js/yappers-bot.mjs";
import { legalMoves, moveUci, newGame, opposite, playUci } from "./chess-rules.mjs";

const bot = createBot();
const games = new Map();

const command = {
  name: "chess",
  description: "Start a game of chess; the bot referees and can play",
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
  if (event.name !== "chess") return;
  const opponent = event.options?.opponent;
  try {
    const sent = await bot.sendYapp({
      space: event.space,
      channel: event.channel,
      yapp: "package:chess.xdc",
      title: "Chess",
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
        ? "Chess is ready. Each player takes a side in the card; the bot referees."
        : "Chess is ready. Take White in the card to play the bot."
    );
  } catch (error) {
    if (error.code === "rate_limited") return;
    await bot.reply(event, `Chess could not start (${error.code}).`);
  }
});

async function resume() {
  for (const key of await keys("chess:")) {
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
    round: 0,
    seats: { w: null, b: opponentAccount ? null : sent.self_addr ?? null },
    moves: [],
    result: null,
    offer: null,
    votes: [],
    // Private: the accounts a challenge names, never published.
    opponent_account: opponentAccount,
    invoker_account: invokerAccount,
    updated_at: Date.now(),
  };
  games.set(record.instance, record);
  // Handlers first: a join may arrive as soon as the first board is out.
  register(record);
  await publish(record);
  return record;
}

function register(record) {
  const yapp = bot.yapp(record.instance);
  yapp.on("join", (payload, update) => joined(record, payload, update));
  yapp.on("move", (payload, update) => moved(record, payload, update));
  yapp.on("resign", (payload, update) => resigned(record, payload, update));
  yapp.on("offer", (payload, update) => offered(record, payload, update));
  yapp.on("accept", (payload, update) => accepted(record, payload, update));
  yapp.on("rematch", (payload, update) => rematch(record, payload, update));
}

function seatOf(record, addr) {
  if (typeof addr !== "string" || !addr) return null;
  if (record.seats.w === addr) return "w";
  if (record.seats.b === addr) return "b";
  return null;
}

function replay(record) {
  const state = newGame();
  for (const uci of record.moves) playUci(state, uci);
  return state;
}

function sameRound(record, payload) {
  return !Number.isInteger(payload?.round) || payload.round === record.round;
}

async function joined(record, payload, update) {
  const account = update.sender;
  const addr = update.sender_addr;
  if (typeof account !== "string" || typeof addr !== "string" || !addr) return;
  if (account === bot.account || seatOf(record, addr)) return;
  if (record.moves.length > 0 || record.round > 0) return;
  if (record.opponent_account) {
    if (account !== record.opponent_account && account !== record.invoker_account) return;
  }
  const wanted = payload?.color === "b" ? "b" : "w";
  const color = !record.seats[wanted] ? wanted : !record.seats[opposite(wanted)] ? opposite(wanted) : null;
  if (!color) return;
  record.seats[color] = addr;
  botMove(record);
  await publish(record);
}

async function moved(record, payload, update) {
  if (record.result || !sameRound(record, payload)) return;
  const color = seatOf(record, update.sender_addr);
  const state = replay(record);
  if (!color || state.position.turn !== color || !record.seats.w || !record.seats.b) return;
  if (Number.isInteger(payload?.ply) && payload.ply !== record.moves.length) return;
  if (!playUci(state, payload?.uci)) return;
  play(record, state, payload.uci);
  botMove(record);
  await publish(record);
}

// A draw offer stands until the other side moves.
function play(record, state, uci) {
  const mover = record.moves.length % 2 === 0 ? "w" : "b";
  record.moves.push(uci);
  if (record.offer && record.offer !== mover) record.offer = null;
  record.result = state.result;
}

async function resigned(record, payload, update) {
  const color = seatOf(record, update.sender_addr);
  if (!color || record.result || !sameRound(record, payload)) return;
  record.result = { kind: "resign", winner: opposite(color) };
  record.offer = null;
  await publish(record);
}

async function offered(record, payload, update) {
  const color = seatOf(record, update.sender_addr);
  if (!color || record.result || record.offer || !sameRound(record, payload)) return;
  // The bot as a player declines by playing on.
  record.offer = color;
  await publish(record);
}

async function accepted(record, payload, update) {
  const color = seatOf(record, update.sender_addr);
  if (!color || record.result || record.offer !== opposite(color) || !sameRound(record, payload)) return;
  record.result = { kind: "agreed", winner: null };
  record.offer = null;
  await publish(record);
}

async function rematch(record, payload, update) {
  const addr = update.sender_addr;
  if (!record.result || !seatOf(record, addr) || !sameRound(record, payload)) return;
  if (!record.votes.includes(addr)) record.votes.push(addr);
  if (seatOf(record, record.self_addr) && !record.votes.includes(record.self_addr)) {
    record.votes.push(record.self_addr);
  }
  if (record.votes.length >= 2) {
    record.round += 1;
    record.seats = { w: record.seats.b, b: record.seats.w };
    record.moves = [];
    record.result = null;
    record.offer = null;
    record.votes = [];
    botMove(record);
  }
  await publish(record);
}

const VALUE = { p: 1, n: 3, b: 3, r: 5, q: 9, k: 0 };

// The bot's move when it holds the side to move: a mate, else the most
// valuable capture, else a varied quiet move.
function botMove(record) {
  if (record.result || !record.self_addr || !record.seats.w || !record.seats.b) return;
  const state = replay(record);
  const turn = state.position.turn;
  if (record.seats[turn] !== record.self_addr) return;
  const moves = legalMoves(state.position);
  if (moves.length === 0) return;
  const mate = moves.find((move) => {
    const probe = replay(record);
    playUci(probe, moveUci(move));
    return probe.result?.kind === "checkmate";
  });
  const captures = moves
    .filter((move) => move.captured)
    .sort((a, b) => VALUE[b.captured.toLowerCase()] - VALUE[a.captured.toLowerCase()]);
  const pick = mate ?? captures[0] ?? moves[(record.moves.length * 7 + 3) % moves.length];
  const uci = moveUci(pick);
  playUci(state, uci);
  play(record, state, uci);
}

async function publish(record) {
  record.updated_at = Date.now();
  await save(record);
  await bot.updateYapp(record.instance, {
    v: 1,
    type: "board",
    kind: "board",
    round: record.round,
    seats: record.seats,
    moves: record.moves,
    result: record.result,
    offer: record.offer,
    votes: record.votes,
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

function key(instance) {
  return `chess:${instance}`;
}
