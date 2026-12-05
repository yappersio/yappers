#!/usr/bin/env node
// /giveaway start|end|reroll|list — timed reaction giveaways with durable kv state.

import { randomBytes, randomInt } from "node:crypto";

import { createBot } from "../../sdk-js/yappers-bot.mjs";

const EMOJI = "🎉";
const INDEX_KEY = "giveaway:index";
const PAGE_SIZE = 200;
const MAX_ITEMS = 200;
const MAX_WINNERS = 20;
const MAX_PRIZE = 200;
const MIN_DURATION_MS = 1_000;
const MAX_DURATION_MS = 30 * 24 * 60 * 60 * 1_000;
const SOFT_LIMIT_BYTES = 900 * 1_024;
const NEW_GIVEAWAY_BYTES = 2_048;
const TIMER_STEP_MS = 2_147_000_000;
const RETRY_BASE_MS = Math.max(0, Number(process.env.GIVEAWAY_RETRY_MS ?? 250));

const usage =
  "Usage: /giveaway start prize:<text> duration:<10m|2h|1d> winners:<1-20>, " +
  "/giveaway end id:<id>, /giveaway reroll id:<id>, or /giveaway list";

const command = {
  name: "giveaway",
  description: "Run a reaction giveaway",
  options: [
    {
      name: "action",
      description: "start, end, reroll or list",
      type: "string",
      required: true,
      choices: ["start", "end", "reroll", "list"].map((value) => ({
        name: value,
        value,
      })),
    },
    { name: "prize", description: "Prize to give away", type: "string" },
    {
      name: "duration",
      description: "How long it runs, such as 10m, 2h or 1d",
      type: "string",
    },
    {
      name: "winners",
      description: "How many winners, 1 to 20",
      type: "integer",
    },
    { name: "id", description: "Giveaway id", type: "string" },
  ],
};

const bot = createBot();
const giveaways = new Map();
const byMessage = new Map();
const locks = new Map();
let indexQueue = Promise.resolve();
let ready = Promise.resolve();

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function request(type, fields = {}) {
  let delay = RETRY_BASE_MS;
  for (let attempt = 0; ; attempt += 1) {
    try {
      // The v1 SDK does not wrap kv_* or ephemeral replies yet; the wire
      // methods are still the documented protocol requests.
      return await bot._request(type, fields);
    } catch (error) {
      if (error.code !== "rate_limited" || attempt >= 3) throw error;
      console.error(`giveaway: rate limited on ${type}, retrying in ${delay}ms`);
      await sleep(delay);
      delay = Math.max(delay * 2, 1);
    }
  }
}

async function kvGet(key) {
  const result = await request("kv_get", { key });
  return result?.value ?? null;
}

function kvSet(key, value) {
  return request("kv_set", { key, value });
}

function kvDelete(key) {
  return request("kv_delete", { key }).catch(() => {});
}

function stateKey(id) {
  return `giveaway:${id}`;
}

function pageKey(id, page) {
  return `giveaway:${id}:entrants:${page}`;
}

function emptyIndex() {
  return { v: 1, items: [], total_bytes: 0 };
}

function normaliseIndex(value) {
  if (!value || typeof value !== "object" || !Array.isArray(value.items)) {
    return emptyIndex();
  }
  const items = value.items.filter(
    (item) => item && typeof item.id === "string" && item.id.length > 0
  );
  return {
    v: 1,
    items,
    total_bytes: items.reduce(
      (sum, item) => sum + (Number.isFinite(item.bytes) ? item.bytes : 0),
      0
    ),
  };
}

async function loadIndex() {
  return normaliseIndex(await kvGet(INDEX_KEY));
}

function estimateBytes(giveaway) {
  const state = Buffer.byteLength(JSON.stringify(giveaway.state), "utf8");
  const pages = giveaway.pages.reduce(
    (sum, page) => sum + Buffer.byteLength(JSON.stringify(page), "utf8") + 40,
    0
  );
  return state + pages;
}

function upsertIndex(index, giveaway) {
  const id = giveaway.state.id;
  const item = {
    id,
    space: giveaway.state.space,
    status: giveaway.state.status,
    entries: giveaway.entrants.size,
    pages: giveaway.pages.length,
    bytes: estimateBytes(giveaway),
    ended_at_ms: giveaway.state.ended_at_ms ?? null,
  };
  index.items = index.items.filter((entry) => entry.id !== id);
  index.items.push(item);
  index.total_bytes = index.items.reduce(
    (sum, entry) => sum + (Number.isFinite(entry.bytes) ? entry.bytes : 0),
    0
  );
}

/** True when the index leaves no room for one more giveaway. */
function indexIsFull(index) {
  return (
    index.items.length >= MAX_ITEMS ||
    index.total_bytes + NEW_GIVEAWAY_BYTES > SOFT_LIMIT_BYTES
  );
}

/**
 * Makes room by forgetting the oldest ended giveaways (their state and entrant pages), so a
 * member who starts and ends many cannot use the bot up for everyone: ended giveaways are
 * history, never a reason to refuse a new one. Active giveaways are never touched.
 */
async function pruneEnded(index) {
  const ended = index.items
    .filter((item) => item.status !== "active")
    .sort((a, b) => (a.ended_at_ms ?? 0) - (b.ended_at_ms ?? 0));
  let changed = false;
  for (const item of ended) {
    if (!indexIsFull(index)) break;
    await kvDelete(stateKey(item.id));
    for (let page = 0; page < (item.pages ?? 0); page += 1) {
      await kvDelete(pageKey(item.id, page));
    }
    index.items = index.items.filter((entry) => entry.id !== item.id);
    index.total_bytes = index.items.reduce(
      (sum, entry) => sum + (Number.isFinite(entry.bytes) ? entry.bytes : 0),
      0
    );
    giveaways.delete(item.id);
    changed = true;
  }
  if (changed) await saveIndex(index);
}

async function saveIndex(index) {
  index.total_bytes = index.items.reduce(
    (sum, entry) => sum + (Number.isFinite(entry.bytes) ? entry.bytes : 0),
    0
  );
  await kvSet(INDEX_KEY, index);
}

function withIndexLock(work) {
  const next = indexQueue.catch(() => {}).then(work);
  indexQueue = next.catch(() => {});
  return next;
}

function saveGiveaway(giveaway) {
  return withIndexLock(async () => {
    giveaway.state.entrant_count = giveaway.entrants.size;
    giveaway.state.entrant_pages = giveaway.pages.length;
    const index = await loadIndex();
    upsertIndex(index, giveaway);
    await kvSet(stateKey(giveaway.state.id), giveaway.state);
    await saveIndex(index);
  });
}

async function loadLive(id) {
  if (giveaways.has(id)) return giveaways.get(id);

  const state = await kvGet(stateKey(id));
  if (!state || state.v !== 1 || state.id !== id) return null;

  const pages = [];
  for (let page = 0; page < (state.entrant_pages ?? 0); page += 1) {
    const value = await kvGet(pageKey(id, page));
    pages.push(Array.isArray(value) ? value.filter((entry) => typeof entry === "string") : []);
  }

  const entrants = new Set();
  for (const page of pages) {
    for (const account of page) {
      if (account && account !== bot.account) entrants.add(account);
    }
  }

  const giveaway = { state, pages, entrants, timer: null };
  state.entrant_count = entrants.size;
  giveaways.set(id, giveaway);
  if (state.message_id) byMessage.set(state.message_id, id);
  return giveaway;
}

function withLock(id, work) {
  const previous = locks.get(id) ?? Promise.resolve();
  const next = previous.catch(() => {}).then(work);
  locks.set(id, next);
  next
    .finally(() => {
      if (locks.get(id) === next) locks.delete(id);
    })
    .catch(() => {});
  return next;
}

function randomId() {
  return randomBytes(4).toString("hex").slice(0, 8);
}

function parseDuration(value) {
  const text = String(value ?? "").trim().toLowerCase();
  const match = /^(\d+)([smhd])$/.exec(text);
  if (!match) return null;
  const amount = Number.parseInt(match[1], 10);
  const unit = { s: 1_000, m: 60_000, h: 3_600_000, d: 86_400_000 }[match[2]];
  const ms = amount * unit;
  if (ms < MIN_DURATION_MS || ms > MAX_DURATION_MS) return null;
  return ms;
}

function parseWinnerCount(value) {
  if (value === undefined || value === null || value === "") return null;
  const count = Number(value);
  if (!Number.isInteger(count) || count < 1 || count > MAX_WINNERS) return null;
  return count;
}

function formatDuration(ms) {
  let left = Math.max(0, ms);
  const parts = [];
  for (const [size, suffix] of [
    [86_400_000, "d"],
    [3_600_000, "h"],
    [60_000, "m"],
    [1_000, "s"],
  ]) {
    const count = Math.floor(left / size);
    if (count > 0) {
      parts.push(`${count}${suffix}`);
      left -= count * size;
    }
    if (parts.length === 2) break;
  }
  return parts.join(" ") || "0s";
}

function stripQuotes(value) {
  const text = String(value ?? "").trim();
  if (text.length >= 2 && text.startsWith('"') && text.endsWith('"')) {
    return text.slice(1, -1);
  }
  return text;
}

function parsePairs(text) {
  const pairs = {};
  const tokens = String(text ?? "").match(/(?:[^\s"]+|"[^"]*")+/g) ?? [];
  for (const token of tokens) {
    const match = /^([a-z]+):(.*)$/i.exec(token);
    if (match) {
      pairs[match[1].toLowerCase()] = stripQuotes(match[2]);
    } else if (!pairs.prize) {
      pairs.prize = stripQuotes(token);
    }
  }
  return pairs;
}

function commandInput(event) {
  const given = event.options && typeof event.options === "object" ? event.options : {};
  let args = String(event.args ?? "").trim();
  let action = String(given.action ?? "").trim().toLowerCase();

  if (!action && args) {
    const first = args.split(/\s+/, 1)[0];
    action = first.toLowerCase();
    args = args.slice(first.length).trim();
  }

  const pairs = parsePairs(args);
  return {
    action,
    prize: given.prize ?? pairs.prize,
    duration: given.duration ?? pairs.duration,
    winners: given.winners ?? pairs.winners,
    id: given.id ?? pairs.id,
  };
}

function invokerAccount(event) {
  const invoker = event.invoker;
  if (typeof invoker === "string") return invoker;
  if (invoker && typeof invoker === "object") {
    return invoker.account || invoker.id || null;
  }
  return event.message?.author?.account ?? null;
}

// Protocol v1 command events do not publish Space roles yet. Until they do,
// management is restricted to the member who started the giveaway.
function canManage(event, giveaway) {
  const creator = giveaway.state.creator;
  return Boolean(creator) && invokerAccount(event) === creator;
}

async function ephemeralReply(event, text) {
  try {
    return await request("send_message", {
      space: event.space,
      channel: event.channel,
      text,
      reply_to: event.message?.id ?? undefined,
      ephemeral: true,
    });
  } catch (error) {
    if (error.code === "invalid" || error.code === "forbidden") {
      return bot.reply(event, text);
    }
    throw error;
  }
}

async function sendMessage(event, text, extra = {}) {
  return request("send_message", {
    space: event.space,
    channel: event.channel,
    thread: event.thread ?? undefined,
    text,
    ...extra,
  });
}

async function reactTo(space, channel, messageId) {
  return request("react", { space, channel, message_id: messageId, emoji: EMOJI });
}

async function deleteMessage(space, channel, messageId) {
  return request("delete_message", { space, channel, message_id: messageId });
}

function announcementText(state) {
  return [
    `🎉 Giveaway: ${state.prize}`,
    `React with ${EMOJI} to enter.`,
    `Ends in ${formatDuration(state.duration_ms)} · ${state.winners} winner${
      state.winners === 1 ? "" : "s"
    }`,
    `ID: ${state.id}`,
  ].join("\n");
}

async function memberNames(space) {
  const names = new Map();
  let after;
  try {
    for (let page = 0; page < 50; page += 1) {
      const result = await request("list_members", {
        space,
        after: after ?? undefined,
        limit: 500,
      });
      for (const member of result?.members ?? []) {
        if (member?.account) {
          names.set(member.account, String(member.name || member.account.slice(0, 8)));
        }
      }
      if (!result?.next) break;
      after = result.next;
    }
  } catch (error) {
    console.error(`giveaway: could not list members: ${error.code || error.message}`);
  }
  return names;
}

function pickWinners(pool, count) {
  const left = [...pool];
  const picked = [];
  while (picked.length < count && left.length > 0) {
    const index = randomInt(left.length);
    picked.push(left.splice(index, 1)[0]);
  }
  return picked;
}

function clearTimer(giveaway) {
  if (giveaway.timer) {
    clearTimeout(giveaway.timer);
    giveaway.timer = null;
  }
}

function armTimer(giveaway) {
  clearTimer(giveaway);
  if (giveaway.state.status !== "active") return;

  const left = giveaway.state.ends_at_ms - Date.now();
  if (left <= 0) {
    finish(giveaway).catch((error) =>
      console.error(`giveaway: could not end ${giveaway.state.id}: ${error?.stack || error}`)
    );
    return;
  }

  giveaway.timer = setTimeout(() => armTimer(giveaway), Math.min(left, TIMER_STEP_MS));
}

async function finish(giveaway) {
  if (giveaway.state.status !== "active") return;

  giveaway.state.status = "ended";
  giveaway.state.ended_at_ms = Date.now();
  giveaway.state.entrant_count = giveaway.entrants.size;

  const pool = [...giveaway.entrants].filter((account) => account !== bot.account);
  const picked = pickWinners(pool, giveaway.state.winners);
  giveaway.state.winners_list = picked;

  clearTimer(giveaway);
  try {
    await announceWinners(giveaway, picked, false);
  } finally {
    byMessage.delete(giveaway.state.message_id);
    await saveGiveaway(giveaway).catch((error) => {
      console.error(`giveaway: could not save ${giveaway.state.id}: ${error?.stack || error}`);
    });
  }
}

async function announceWinners(giveaway, picked, rerolled) {
  const state = giveaway.state;
  const names = await memberNames(state.space);
  const mentions = picked.length
    ? picked.map((account) => `@${names.get(account) || account.slice(0, 8)}`).join(", ")
    : "no entrants";

  const text = [
    rerolled ? `🎉 Giveaway rerolled: ${state.prize}` : `🎉 Giveaway ended: ${state.prize}`,
    `Winners: ${mentions}`,
    `Entries: ${state.entrant_count}`,
    `ID: ${state.id}`,
  ].join("\n");

  const endedText = [
    `🎉 Giveaway ended: ${state.prize}`,
    `Winner${picked.length === 1 ? "" : "s"}: ${mentions} · Entries: ${state.entrant_count}`,
    `ID: ${state.id}`,
  ].join("\n");

  try {
    await request("send_message", {
      space: state.space,
      channel: state.channel,
      thread: state.thread ?? undefined,
      text,
      reply_to: state.message_id,
    });
  } catch (error) {
    if (error.code !== "not_found") {
      console.error(`giveaway: could not reply to ${state.id}: ${error.code || error.message}`);
    } else {
      await request("send_message", {
        space: state.space,
        channel: state.channel,
        thread: state.thread ?? undefined,
        text,
      }).catch((fallback) =>
        console.error(`giveaway: could not post the result for ${state.id}: ${fallback.code}`)
      );
    }
  }

  try {
    await request("edit_message", {
      space: state.space,
      channel: state.channel,
      message_id: state.message_id,
      text: endedText,
    });
  } catch (error) {
    if (error.code !== "not_found") {
      console.error(`giveaway: could not edit ${state.id}: ${error.code || error.message}`);
    }
  }
}

async function startGiveaway(event, input) {
  const prize = String(input.prize ?? "").trim();
  const duration = parseDuration(input.duration);
  const winners = parseWinnerCount(input.winners);

  if (!prize || prize.length > MAX_PRIZE) {
    await ephemeralReply(event, usage);
    return;
  }
  if (!duration) {
    await ephemeralReply(event, `Use 1s to 30d for duration. ${usage}`);
    return;
  }
  if (!winners) {
    await ephemeralReply(event, `Winners must be a whole number from 1 to ${MAX_WINNERS}. ${usage}`);
    return;
  }

  const index = await loadIndex();
  if (indexIsFull(index)) await pruneEnded(index);
  if (indexIsFull(index)) {
    await ephemeralReply(
      event,
      "The bot's storage is almost full. End old giveaways before starting another, or ask the operator to clear the bot's storage."
    );
    return;
  }

  let id = randomId();
  while (index.items.some((item) => item.id === id)) id = randomId();

  const creator = invokerAccount(event);
  if (!creator) {
    await ephemeralReply(event, "I could not tell who invoked this command.");
    return;
  }

  const state = {
    v: 1,
    id,
    space: event.space,
    channel: event.channel,
    thread: event.thread ?? null,
    message_id: null,
    creator,
    prize,
    duration_ms: duration,
    winners,
    ends_at_ms: Date.now() + duration,
    status: "active",
    entrant_count: 0,
    entrant_pages: 0,
    winners_list: [],
    created_at_ms: Date.now(),
    ended_at_ms: null,
  };

  const sent = await sendMessage(event, announcementText(state));
  state.message_id = sent.message_id;

  try {
    await reactTo(state.space, state.channel, state.message_id);
  } catch (error) {
    await deleteMessage(state.space, state.channel, state.message_id).catch(() => {});
    throw error;
  }

  const giveaway = { state, pages: [], entrants: new Set(), timer: null };
  try {
    await withIndexLock(async () => {
      const fresh = await loadIndex();
      if (fresh.total_bytes + NEW_GIVEAWAY_BYTES > SOFT_LIMIT_BYTES) {
        const error = new Error("the bot's storage is almost full");
        error.code = "quota";
        throw error;
      }
      upsertIndex(fresh, giveaway);
      await kvSet(stateKey(id), state);
      await saveIndex(fresh);
    });
  } catch (error) {
    await kvDelete(stateKey(id));
    await deleteMessage(state.space, state.channel, state.message_id).catch(() => {});
    throw error;
  }

  giveaways.set(id, giveaway);
  byMessage.set(state.message_id, id);
  armTimer(giveaway);

  await ephemeralReply(
    event,
    `Giveaway ${id} started for ${formatDuration(duration)}. React with ${EMOJI} to enter.`
  ).catch((error) => {
    console.error(`giveaway: could not confirm ${id}: ${error.code || error.message}`);
  });
}

async function endGiveaway(event, id) {
  const giveaway = await loadLive(id);
  if (!giveaway) {
    await ephemeralReply(event, `No giveaway with id ${id}. Use /giveaway list to see active ones.`);
    return;
  }
  if (!canManage(event, giveaway)) {
    await ephemeralReply(event, "Only the member who started this giveaway can end it.");
    return;
  }
  if (giveaway.state.status !== "active") {
    await ephemeralReply(event, `Giveaway ${id} has already ended.`);
    return;
  }

  await withLock(id, () => finish(giveaway));
}

async function rerollGiveaway(event, id) {
  const giveaway = await loadLive(id);
  if (!giveaway) {
    await ephemeralReply(event, `No giveaway with id ${id}.`);
    return;
  }
  if (!canManage(event, giveaway)) {
    await ephemeralReply(event, "Only the member who started this giveaway can reroll it.");
    return;
  }
  if (giveaway.state.status !== "ended") {
    await ephemeralReply(event, `End giveaway ${id} before rerolling it.`);
    return;
  }

  await withLock(id, async () => {
    const previous = new Set(giveaway.state.winners_list ?? []);
    const pool = [...giveaway.entrants].filter(
      (account) => account !== bot.account && !previous.has(account)
    );
    if (pool.length === 0) {
      await ephemeralReply(event, "There are no other entrants to reroll from.");
      return;
    }

    const picked = pickWinners(pool, Math.min(giveaway.state.winners, pool.length));
    giveaway.state.winners_list = picked;
    giveaway.state.ended_at_ms = Date.now();
    await announceWinners(giveaway, picked, true);
    await saveGiveaway(giveaway);
  });
}

async function listGiveaways(event) {
  const index = await loadIndex();
  const active = index.items.filter(
    (item) => item.status === "active" && item.space === event.space
  );

  if (active.length === 0) {
    await bot.reply(event, "No active giveaways in this Space.");
    return;
  }

  const lines = active.map((item) => {
    const state = giveaways.get(item.id)?.state;
    const left = state
      ? formatDuration(state.ends_at_ms - Date.now())
      : "an unknown time";
    return `• ${item.id} — ${state?.prize ?? "a prize"} · ends in ${left} · ${item.entries ?? 0} entries`;
  });

  await bot.reply(event, ["Active giveaways:", ...lines].join("\n"));
}

async function handleCommand(event) {
  const input = commandInput(event);
  switch (input.action) {
    case "start":
      await startGiveaway(event, input);
      return;
    case "end":
      if (!input.id) {
        await ephemeralReply(event, usage);
        return;
      }
      await endGiveaway(event, String(input.id));
      return;
    case "reroll":
      if (!input.id) {
        await ephemeralReply(event, usage);
        return;
      }
      await rerollGiveaway(event, String(input.id));
      return;
    case "list":
      await listGiveaways(event);
      return;
    default:
      await ephemeralReply(event, usage);
  }
}

async function resume() {
  const index = await loadIndex();
  for (const item of index.items) {
    if (item.status !== "active") continue;
    try {
      const giveaway = await loadLive(item.id);
      if (!giveaway || giveaway.state.status !== "active") {
        item.status = "missing";
        continue;
      }
      armTimer(giveaway);
    } catch (error) {
      console.error(`giveaway: could not resume ${item.id}: ${error?.stack || error}`);
    }
  }
  await withIndexLock(() => saveIndex(index)).catch((error) =>
    console.error(`giveaway: could not save the index: ${error.code || error.message}`)
  );
}

async function trackReaction(event, added) {
  if (event.emoji !== EMOJI || !event.message_id || !event.account) return;
  await ready;
  if (!event.account || event.account === bot.account) return;

  const id = byMessage.get(event.message_id);
  if (!id) return;

  await withLock(id, async () => {
    const giveaway = await loadLive(id);
    if (!giveaway || giveaway.state.status !== "active") return;

    if (added) {
      if (giveaway.entrants.has(event.account)) return;

      const index = await loadIndex();
      if (index.total_bytes + 80 > SOFT_LIMIT_BYTES) {
        console.error(`giveaway: ${id} is not taking new entries; storage is almost full`);
        return;
      }

      let page = giveaway.pages[giveaway.pages.length - 1];
      let created = false;
      if (!page || page.length >= PAGE_SIZE) {
        page = [];
        giveaway.pages.push(page);
        created = true;
      }
      page.push(event.account);
      giveaway.entrants.add(event.account);

      try {
        await kvSet(pageKey(id, giveaway.pages.length - 1), page);
        await saveGiveaway(giveaway);
      } catch (error) {
        page.pop();
        giveaway.entrants.delete(event.account);
        if (created) giveaway.pages.pop();
        throw error;
      }
      return;
    }

    for (let pageIndex = 0; pageIndex < giveaway.pages.length; pageIndex += 1) {
      const page = giveaway.pages[pageIndex];
      const at = page.indexOf(event.account);
      if (at < 0) continue;

      page.splice(at, 1);
      giveaway.entrants.delete(event.account);
      await kvSet(pageKey(id, pageIndex), page);
      await saveGiveaway(giveaway);
      return;
    }
  });
}

bot.on("hello", () => {
  ready = (async () => {
    try {
      await request("register_commands", { commands: [command] });
    } catch (error) {
      console.error(`giveaway: could not register commands: ${error.code || error.message}`);
    }
    try {
      await resume();
    } catch (error) {
      console.error(`giveaway: could not resume: ${error.code || error.message}`);
    }
  })();
});

bot.on("command", async (event) => {
  if (event.name !== command.name) return;
  await ready;
  try {
    await handleCommand(event);
  } catch (error) {
    console.error(`giveaway: command failed: ${error?.stack || error}`);
    const text =
      error.code === "quota"
        ? "The bot's storage quota is full. Ask the operator to clear old giveaway state."
        : "Something went wrong. Try again in a moment.";
    await ephemeralReply(event, text).catch(() => {});
  }
});

bot.on("reaction_added", (event) => trackReaction(event, true));
bot.on("reaction_removed", (event) => trackReaction(event, false));

// Keep the timer chain from an old process from lingering if the server closes us.
process.on("SIGTERM", () => {
  for (const giveaway of giveaways.values()) clearTimer(giveaway);
  process.exit(0);
});
