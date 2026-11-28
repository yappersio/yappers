#!/usr/bin/env node
// /boncuk — post the boncuk Yapp, keep its bead ledger, answer private balances.

import { createBot } from "../../sdk-js/yappers-bot.mjs";

const CLAIM_COOLDOWN_MS = 15_000;
const SEEN_LIMIT = 500;

const bot = createBot();
const games = new Map();

const command = {
  name: "boncuk",
  description: "Post the boncuk bead game",
};

bot.on("hello", async () => {
  await bot.registerCommands([command]);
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
    await game(event.space, event.channel, sent.instance, sent.message_id ?? null);
    await bot.reply(event, "Boncuk is ready. Claim a bead in the card.");
  } catch (error) {
    if (error.code === "rate_limited") return;
    await bot.reply(event, `The bead game could not start (${error.code}).`);
  }
});

async function game(space, channel, instance, messageId) {
  const existing = games.get(instance);
  if (existing) return existing;
  const record = {
    v: 1,
    instance,
    space,
    channel,
    message_id: messageId,
    total: 0,
    claims: 0,
    balances: {},
    seen: [],
    last_serial: 0,
    cooldowns: {},
  };
  games.set(instance, record);
  await bot.kv.set(key(instance), record);
  await publish(record);
  bot.yapp(instance).on("claim", (payload, update) => claim(record, payload, update));
  bot.yapp(instance).handle(
    "balance",
    async (interaction) => {
      // The caller comes from the verified interaction, never from params.
      const balance = record.balances[interaction.sender] ?? 0;
      await interaction.result({ balance });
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
  await publish(record);
  return record;
}

async function claim(record, payload, update) {
  const sender = update.sender;
  if (typeof sender !== "string" || !sender) return;
  if (payload?.v !== 1 || (payload.type ?? payload.kind) !== "claim") return;
  if (typeof update.serial === "number" && update.serial <= record.last_serial) return;
  const op = typeof payload.op === "string" ? payload.op.slice(0, 128) : "";
  if (op && record.seen.includes(op)) return;
  record.last_serial = Math.max(record.last_serial, update.serial ?? 0);
  const now = Date.now();
  if ((record.cooldowns[sender] ?? 0) > now) return;
  record.cooldowns[sender] = now + CLAIM_COOLDOWN_MS;
  record.balances[sender] = (record.balances[sender] ?? 0) + 1;
  record.total += 1;
  record.claims += 1;
  if (op) {
    record.seen.push(op);
    if (record.seen.length > SEEN_LIMIT) record.seen.splice(0, record.seen.length - SEEN_LIMIT);
  }
  await bot.kv.set(key(record.instance), record);
  await publish(record);
}

async function publish(record) {
  const last = Object.entries(record.balances).reduce(
    (best, [account, count]) => (count > best.count ? { account, count } : best),
    { account: "", count: 0 }
  );
  await bot.updateYapp(record.instance, {
    v: 1,
    type: "ledger",
    kind: "ledger",
    total: record.total,
    claims: record.claims,
    // The ledger is the bot's; the app only needs the aggregate and the leader.
    last:
      last.count > 0
        ? { addr: last.account.slice(0, 8), name: "a member", amount: last.count }
        : null,
  });
}

function key(instance) {
  return `boncuk:${instance}`;
}
