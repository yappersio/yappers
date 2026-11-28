#!/usr/bin/env node
// /boncuk — post the boncuk Yapp, keep its bead ledger, answer private balances.
//
// Published state never carries an account id: a claim is attributed only by
// its per-instance keyed `sender_addr`, and the ledger publishes totals only.
// A member's balance and cooldown live in that member's own kv key, so a
// thousand members never grow one value past the 64 KiB limit.

import { createBot } from "../../sdk-js/yappers-bot.mjs";

const CLAIM_COOLDOWN_MS = 15_000;
const SEEN_LIMIT = 32;
const OP_LIMIT = 32;

const bot = createBot();
const games = new Map();
const locks = new Map();

const command = {
  name: "boncuk",
  description: "Post the boncuk bead game",
};

bot.on("hello", async () => {
  await bot.registerCommands([command]);
  await resume();
});

bot.on("command", async (event) => {
  if (event.name !== "boncuk") return;
  try {
    const sent = await bot.sendYapp({
      space: event.space,
      channel: event.channel,
      yapp: "package:boncuk.xdc",
      title: "Boncuk",
    });
    await game(event.space, event.channel, sent);
    await bot.reply(event, "Boncuk is ready. Claim a bead in the card.");
  } catch (error) {
    if (error.code === "rate_limited") return;
    await bot.reply(event, `The bead game could not start (${error.code}).`);
  }
});

async function resume() {
  for (const key of await keys("boncuk:")) {
    if (key.split(":").length !== 2) continue;
    const record = await bot.kv.get(key);
    if (!record || record.v !== 1 || typeof record.instance !== "string") continue;
    games.set(record.instance, record);
    await recount(record);
    register(record);
  }
}

async function game(space, channel, sent) {
  const existing = games.get(sent.instance);
  if (existing) return existing;
  const record = {
    v: 1,
    instance: sent.instance,
    space,
    channel,
    message_id: sent.message_id ?? null,
    self_addr: sent.self_addr ?? null,
    total: 0,
    claims: 0,
    seen: [],
    last_serial: 0,
    updated_at: Date.now(),
  };
  games.set(record.instance, record);
  await save(record);
  await publish(record);
  register(record);
  return record;
}

function register(record) {
  bot.yapp(record.instance).on("claim", (payload, update) =>
    claim(record, payload, update)
  );
  bot.yapp(record.instance).handle(
    "balance",
    async (interaction) => {
      // The caller comes from the verified interaction, never from params.
      const member = await memberState(record, interaction.sender);
      await interaction.result({ balance: member.balance });
    },
    {
      params: {
        type: "object",
        properties: {},
        required: [],
        additionalProperties: false,
      },
      cooldownMs: 1_000,
    }
  );
}

function withLock(instance, work) {
  const previous = locks.get(instance) ?? Promise.resolve();
  const next = previous.catch(() => {}).then(work);
  locks.set(instance, next);
  next.finally(() => {
    if (locks.get(instance) === next) locks.delete(instance);
  }).catch(() => {});
  return next;
}

async function claim(record, payload, update) {
  return withLock(record.instance, () => applyClaim(record, payload, update));
}

async function applyClaim(record, payload, update) {
  const account = update.sender;
  if (typeof account !== "string" || !account) return;
  if (payload?.v !== 1 || (payload.type ?? payload.kind) !== "claim") return;
  if (typeof update.serial === "number") {
    record.last_serial = Math.max(record.last_serial, update.serial);
  }
  const op = typeof payload.op === "string" ? payload.op.slice(0, OP_LIMIT) : "";
  if (op && record.seen.includes(op)) {
    await save(record);
    return;
  }
  const member = await memberState(record, account);
  const now = Date.now();
  if (member.cooldown_until > now) {
    await save(record);
    return;
  }
  member.balance += 1;
  member.claims = (member.claims ?? 0) + 1;
  member.cooldown_until = now + CLAIM_COOLDOWN_MS;
  member.last_op = op;
  await bot.kv.set(memberKey(record.instance, account), member);
  record.total += 1;
  record.claims += 1;
  if (op) {
    record.seen.push(op);
    if (record.seen.length > SEEN_LIMIT) {
      record.seen.splice(0, record.seen.length - SEEN_LIMIT);
    }
  }
  await save(record);
  await publish(record);
}

async function publish(record) {
  await bot.updateYapp(record.instance, {
    v: 1,
    type: "ledger",
    kind: "ledger",
    total: record.total,
    claims: record.claims,
    // Totals only: nothing derived from an account id is published.
    last: { amount: 1 },
  });
}

async function memberState(record, account) {
  const key = memberKey(record.instance, account);
  const held = await bot.kv.get(key);
  if (held && held.v === 1) {
    return {
      v: 1,
      balance: Number.isInteger(held.balance) && held.balance >= 0 ? held.balance : 0,
      claims: Number.isInteger(held.claims) && held.claims >= 0 ? held.claims : 0,
      cooldown_until: Number.isFinite(held.cooldown_until) ? held.cooldown_until : 0,
      last_op: typeof held.last_op === "string" ? held.last_op.slice(0, OP_LIMIT) : "",
    };
  }
  return { v: 1, balance: 0, claims: 0, cooldown_until: 0, last_op: "" };
}

function save(record) {
  record.updated_at = Date.now();
  return bot.kv.set(key(record.instance), record);
}

/// A crash may land between a member's balance save and the game record's
/// totals save. The members' keys are the ledger, so a restart derives the
/// totals from them instead of trusting the stale record.
async function recount(record) {
  let total = 0;
  let claims = 0;
  for (const memberKeyName of await keys(`boncuk:${record.instance}:m:`)) {
    const held = await bot.kv.get(memberKeyName);
    if (!held || held.v !== 1) continue;
    total += Number.isInteger(held.balance) && held.balance > 0 ? held.balance : 0;
    claims += Number.isInteger(held.claims) && held.claims > 0 ? held.claims : 0;
  }
  record.total = total;
  record.claims = claims;
  await save(record);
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
  return `boncuk:${instance}`;
}

function memberKey(instance, account) {
  return `boncuk:${instance}:m:${account}`;
}
