#!/usr/bin/env node
// Spacecoin: a Space's coin ledger, refereed by the bot. `/coin start` posts the Spacecoin Yapp;
// members claim, shop and pay through the card (Yapp host calls) or `/coin` commands. Both reach
// the same ledger in the bot's kv and every change republishes the card's state.
//
// The rules are the Yapp's own (yapp/ledger.js), the same ones a person's page uses when a person
// hosts the card. The bot is the only authority: the page renders only the deployer's state.
//
// kv layout (per Space; nothing published carries an account id):
//   sc:<space>            the Space's config, admin roles, card, feed, recent accounts, seq
//   sc:<space>:a:<acct>   one member's account: balance, elma, last claim, card address, name
//   sc:i:<instance>       which Space a card belongs to

import { createBot } from "../../sdk-js/yappers-bot.mjs";
import {
  LIMITS,
  buy,
  claim,
  claimWait,
  cleanName,
  feedEntry,
  grant,
  isCount,
  newConfig,
  pushFeed,
  readAccount,
  readConfig,
  reset,
  setCooldown,
  setPrice,
  stateUpdate,
  transfer,
} from "./yapp/ledger.js";

const RECENT = 50;
const MAX_ROLES = 16;
const HEX = /^@?([0-9a-f]{64})$/;

const COMMAND = {
  name: "coin",
  description: "Spacecoin: balance, transfer, buy elma; admins grant, reset, price, cooldown",
};

const USAGE =
  "Usage: /coin start | balance [@user] | transfer @user <amount> | buy elma [n]" +
  " | grant @user <amount> | reset @user | price elma <n> | cooldown <minutes> | role <role id>";

const bot = createBot();
const locks = new Map();

bot.on("hello", async () => {
  await bot.registerCommands([COMMAND]);
  await resume();
});

bot.on("command", async (event) => {
  if (event.name !== "coin") return;
  try {
    await bot.reply(event, await command(event));
  } catch (error) {
    if (error?.code === "rate_limited") return;
    await bot.reply(event, `Spacecoin could not do that (${error?.code ?? "internal"}).`).catch(() => {});
  }
});

// ---------------------------------------------------------------------------------------------
// Storage

function spaceKey(space) {
  return `sc:${space}`;
}
function accountKey(space, account) {
  return `sc:${space}:a:${account}`;
}
function instanceKey(instance) {
  return `sc:i:${instance}`;
}

async function loadSpace(space) {
  const held = await bot.kv.get(spaceKey(space));
  return {
    v: 1,
    space,
    config: readConfig(held?.config ?? newConfig()),
    admin_roles: Array.isArray(held?.admin_roles)
      ? held.admin_roles.filter((role) => typeof role === "string" && HEX.test(role)).slice(0, MAX_ROLES)
      : [],
    instance: typeof held?.instance === "string" ? held.instance : null,
    channel: typeof held?.channel === "string" ? held.channel : null,
    message_id: typeof held?.message_id === "string" ? held.message_id : null,
    feed: Array.isArray(held?.feed) ? held.feed.slice(-LIMITS.MAX_FEED) : [],
    recent: Array.isArray(held?.recent) ? held.recent.filter((a) => typeof a === "string").slice(-RECENT) : [],
    seq: isCount(held?.seq, 0, Number.MAX_SAFE_INTEGER) ? held.seq : 0,
  };
}

async function loadAccount(space, account) {
  const held = await bot.kv.get(accountKey(space, account));
  return {
    ...readAccount(held),
    addr: typeof held?.addr === "string" ? held.addr : null,
    addr_instance: typeof held?.addr_instance === "string" ? held.addr_instance : null,
    name: cleanName(held?.name),
  };
}

async function saveAccount(space, account, record) {
  await bot.kv.set(accountKey(space, account), { v: 1, ...record });
}

function touch(record, account) {
  record.recent = record.recent.filter((held) => held !== account);
  record.recent.push(account);
  if (record.recent.length > RECENT) record.recent.splice(0, record.recent.length - RECENT);
}

/** One queue per key; several keys are taken in sorted order, so two calls never deadlock. */
async function withLocks(keys, work) {
  const releases = [];
  for (const key of [...new Set(keys)].sort()) {
    const previous = locks.get(key) ?? Promise.resolve();
    let release;
    const gate = new Promise((resolve) => { release = resolve; });
    const tail = previous.then(() => gate);
    locks.set(key, tail);
    await previous;
    releases.push(() => {
      release();
      if (locks.get(key) === tail) locks.delete(key);
    });
  }
  try {
    return await work();
  } finally {
    for (const release of releases.reverse()) release();
  }
}

// ---------------------------------------------------------------------------------------------
// The ledger's operations: each takes the Space's lock and its accounts' locks, applies the
// shared rule, saves, then republishes the card.

/** `work(record, load)` under the Space's lock and `accounts`' locks; saved and published after. */
async function mutate(space, accounts, work) {
  const keys = [spaceKey(space), ...accounts.map((account) => accountKey(space, account))];
  return withLocks(keys, async () => {
    const record = await loadSpace(space);
    const loaded = new Map();
    for (const account of accounts) loaded.set(account, await loadAccount(space, account));
    const result = await work(record, loaded);
    if (result.ok) {
      for (const [account, held] of loaded) {
        await saveAccount(space, account, held);
        touch(record, account);
      }
      record.seq += 1;
      await bot.kv.set(spaceKey(space), record);
      await publish(record);
    }
    return result;
  });
}

function learn(held, instance, addr, name) {
  if (typeof addr === "string" && addr) {
    held.addr = addr;
    held.addr_instance = instance;
  }
  const cleaned = cleanName(name);
  if (cleaned) held.name = cleaned;
}

async function opClaim(space, account, now, who = {}) {
  return mutate(space, [account], async (record, loaded) => {
    const held = loaded.get(account);
    learn(held, record.instance, who.addr, who.name);
    const result = claim(held, record.config, now);
    if (result.ok) pushFeed(record.feed, feedEntry("claim", held.addr ?? "", held.name, result.amount, now));
    return { ...result, elma: held.elma };
  });
}

async function opBuy(space, account, item, count, now, who = {}) {
  return mutate(space, [account], async (record, loaded) => {
    const held = loaded.get(account);
    learn(held, record.instance, who.addr, who.name);
    const result = buy(held, record.config, item, count);
    if (result.ok) pushFeed(record.feed, feedEntry("buy", held.addr ?? "", held.name, count, now));
    return result;
  });
}

async function opTransfer(space, from, to, amount, now, who = {}) {
  if (from === to) return { ok: false, code: "self" };
  return mutate(space, [from, to], async (record, loaded) => {
    const payer = loaded.get(from);
    learn(payer, record.instance, who.addr, who.name);
    const result = transfer(payer, loaded.get(to), amount);
    if (result.ok) pushFeed(record.feed, feedEntry("transfer", payer.addr ?? "", payer.name, amount, now));
    return result;
  });
}

async function opGrant(space, to, amount, now) {
  return mutate(space, [to], async (record, loaded) => {
    const held = loaded.get(to);
    const result = grant(held, amount);
    if (result.ok) pushFeed(record.feed, feedEntry("grant", held.addr ?? "", held.name, amount, now));
    return result;
  });
}

async function opReset(space, account) {
  return mutate(space, [account], async (_record, loaded) => reset(loaded.get(account)));
}

async function opConfig(space, change) {
  return mutate(space, [], async (record) => change(record));
}

// ---------------------------------------------------------------------------------------------
// The card

async function publish(record) {
  if (!record.instance) return;
  const rows = [];
  for (const account of [...record.recent].reverse()) {
    const held = await loadAccount(record.space, account);
    if (!held.addr || held.addr_instance !== record.instance) continue;
    rows.push({ a: held.addr, n: held.name, b: held.balance, e: held.elma, c: held.last_claim_ms, s: 0, r: null });
    if (rows.length >= LIMITS.MAX_PAGE_ACCOUNTS) break;
  }
  try {
    await bot.updateYapp(
      record.instance,
      stateUpdate({ authority: "bot", config: record.config, rows, feed: record.feed, seq: record.seq })
    );
  } catch (error) {
    // A paced card catches up with the next change; the ledger is already saved.
    console.error(`spacecoin: the card was not updated (${error?.code ?? error})`);
  }
}

async function start(event) {
  const sent = await bot.sendYapp({
    space: event.space,
    channel: event.channel,
    yapp: "package:spacecoin.xdc",
    title: "Spacecoin",
  });
  await bot.kv.set(instanceKey(sent.instance), { v: 1, space: event.space });
  register(sent.instance, event.space);
  await opConfig(event.space, (record) => {
    record.instance = sent.instance;
    record.channel = event.channel;
    record.message_id = sent.message_id ?? null;
    return { ok: true };
  });
  return sent;
}

async function resume() {
  let after;
  for (;;) {
    const page = await bot.kv.list({ prefix: "sc:i:", after, limit: 200 });
    for (const key of page.keys) {
      const held = await bot.kv.get(key);
      if (held?.v === 1 && typeof held.space === "string") register(key.slice(5), held.space);
    }
    if (!page.next) return;
    after = page.next;
  }
}

const EMPTY = { type: "object", properties: {}, required: [], additionalProperties: false };

function register(instance, space) {
  const card = bot.yapp(instance);
  const who = (interaction) => ({ addr: interaction.senderAddr });
  const answer = async (interaction, result) => {
    // A refusal is an answer too: the page shows it.
    await interaction.result(result);
  };
  card.handle(
    "info",
    async (interaction) => {
      const record = await loadSpace(space);
      const held = await loadAccount(space, interaction.sender);
      await answer(interaction, {
        spacecoin: 1,
        config: record.config,
        me: { balance: held.balance, elma: held.elma, wait_ms: claimWait(held, record.config, Date.now()) },
      });
    },
    { params: EMPTY, cooldownMs: 500 }
  );
  card.handle(
    "claim",
    async (interaction) => answer(interaction, await opClaim(space, interaction.sender, Date.now(), who(interaction))),
    { params: EMPTY, cooldownMs: 500 }
  );
  card.handle(
    "buy",
    async (interaction) => {
      const { item = "elma", n = 1 } = interaction.params ?? {};
      await answer(interaction, await opBuy(space, interaction.sender, item, n, Date.now(), who(interaction)));
    },
    {
      params: {
        type: "object",
        properties: { item: { type: "string" }, n: { type: "integer" } },
        required: [],
        additionalProperties: false,
      },
      cooldownMs: 500,
    }
  );
  card.handle(
    "transfer",
    async (interaction) => {
      const { to, amount } = interaction.params ?? {};
      const target = await accountByAddr(space, instance, to);
      if (!target) return answer(interaction, { ok: false, code: "unknown_member" });
      await answer(interaction, await opTransfer(space, interaction.sender, target, amount, Date.now(), who(interaction)));
    },
    {
      params: {
        type: "object",
        properties: { to: { type: "string" }, amount: { type: "integer" } },
        required: ["to", "amount"],
        additionalProperties: false,
      },
      cooldownMs: 500,
    }
  );
}

/** The account behind a card address the bot has seen (a recent account of this card). */
async function accountByAddr(space, instance, addr) {
  if (typeof addr !== "string" || !addr) return null;
  const record = await loadSpace(space);
  for (const account of record.recent) {
    const held = await loadAccount(space, account);
    if (held.addr === addr && held.addr_instance === instance) return account;
  }
  return null;
}

// ---------------------------------------------------------------------------------------------
// Commands

/** A 64-hex id in a token (an `@` in front is fine). */
function hexArg(token) {
  const match = typeof token === "string" ? HEX.exec(token.trim().toLowerCase()) : null;
  return match ? match[1] : null;
}

/**
 * The member a token names: a 64-hex account id, or for an `@Name` the event's next mention
 * (the app resolves a typed mention to its account; the text keeps only the name).
 */
function memberArgOf(event) {
  const mentioned = (Array.isArray(event.mentions?.users) ? event.mentions.users : []).filter(
    (account) => typeof account === "string" && HEX.test(account) && account !== bot.account
  );
  return (token) => hexArg(token) ?? (String(token ?? "").startsWith("@") ? mentioned.shift() ?? null : null);
}

function intArg(token) {
  if (typeof token !== "string" || !/^\d{1,9}$/.test(token)) return null;
  return Number(token);
}

async function isAdmin(space, account) {
  if (typeof account !== "string") return false;
  try {
    const { member } = await bot.getMember({ space, account });
    if (member.owner || member.admin) return true;
    const record = await loadSpace(space);
    return member.roles.some((role) => record.admin_roles.includes(role));
  } catch {
    return false;
  }
}

function refusalText(result, extra = "") {
  switch (result.code) {
    case "cooldown":
      return `Too soon: claim again in ${Math.ceil(result.wait_ms / 1000)} s.`;
    case "insufficient":
      return `Not enough coins (${result.balance} held, ${result.need} needed).`;
    case "self":
      return "You cannot pay yourself.";
    case "balance_full":
      return "That balance is full.";
    case "invalid":
      return `That amount is out of range.${extra}`;
    default:
      return `Refused (${result.code}).`;
  }
}

async function command(event) {
  const space = event.space;
  const invoker = event.invoker?.account;
  const name = event.invoker?.name;
  const tokens = String(event.args ?? "").trim().split(/\s+/).filter(Boolean);
  const memberArg = memberArgOf(event);
  const action = (tokens.shift() ?? "").toLowerCase();
  const now = Date.now();
  if (typeof invoker !== "string") return USAGE;
  switch (action) {
    case "start": {
      const record = await loadSpace(space);
      if (record.instance && !(await isAdmin(space, invoker))) {
        return "Spacecoin already runs in this Space; an admin can post a new card.";
      }
      await start(event);
      return "Spacecoin is ready: claim coins in the card.";
    }
    case "balance": {
      const target = tokens.length ? memberArg(tokens[0]) : invoker;
      if (!target) return USAGE;
      const held = await loadAccount(space, target);
      return `${target === invoker ? "You have" : "They have"} ${held.balance} coins and ${held.elma} elma.`;
    }
    case "claim": {
      const result = await opClaim(space, invoker, now, { name });
      return result.ok ? `+${result.amount} coins: you have ${result.balance}.` : refusalText(result);
    }
    case "transfer": {
      const to = memberArg(tokens[0]);
      const amount = intArg(tokens[1]);
      if (!to || amount === null) return USAGE;
      const result = await opTransfer(space, invoker, to, amount, now, { name });
      return result.ok ? `Sent ${amount} coins: you have ${result.balance}.` : refusalText(result);
    }
    case "buy": {
      if ((tokens[0] ?? "").toLowerCase() !== "elma") return USAGE;
      const count = tokens.length > 1 ? intArg(tokens[1]) : 1;
      if (count === null) return USAGE;
      const result = await opBuy(space, invoker, "elma", count, now, { name });
      return result.ok
        ? `Bought ${count} elma for ${result.cost}: ${result.balance} coins and ${result.elma} elma.`
        : refusalText(result, ` Buy 1 to ${LIMITS.MAX_ITEMS} at a time.`);
    }
    case "grant":
    case "reset":
    case "price":
    case "cooldown":
    case "role": {
      if (!(await isAdmin(space, invoker))) return "Only the Space owner, an Admin or a Spacecoin admin role can do that.";
      return admin(space, action, tokens, now, memberArg);
    }
    default:
      return USAGE;
  }
}

async function admin(space, action, tokens, now, memberArg) {
  switch (action) {
    case "grant": {
      const to = memberArg(tokens[0]);
      const amount = intArg(tokens[1]);
      if (!to || amount === null) return USAGE;
      const result = await opGrant(space, to, amount, now);
      return result.ok ? `Granted ${amount}: they have ${result.balance}.` : refusalText(result);
    }
    case "reset": {
      const to = memberArg(tokens[0]);
      if (!to) return USAGE;
      await opReset(space, to);
      return "Their coins and elma are reset.";
    }
    case "price": {
      const price = intArg(tokens[1]);
      if ((tokens[0] ?? "").toLowerCase() !== "elma" || price === null) return USAGE;
      const result = await opConfig(space, (record) => setPrice(record.config, "elma", price));
      return result.ok ? `Elma now costs ${price}.` : refusalText(result);
    }
    case "cooldown": {
      const minutes = intArg(tokens[0]);
      if (minutes === null) return USAGE;
      const result = await opConfig(space, (record) => setCooldown(record.config, minutes));
      return result.ok ? `Claims now wait ${minutes} min.` : refusalText(result, ` 0 to ${LIMITS.MAX_COOLDOWN_MIN}.`);
    }
    case "role": {
      const role = hexArg(tokens[0]);
      if (!role) return USAGE;
      const result = await opConfig(space, (record) => {
        if (record.admin_roles.includes(role)) {
          record.admin_roles = record.admin_roles.filter((held) => held !== role);
        } else {
          if (record.admin_roles.length >= MAX_ROLES) return { ok: false, code: "full" };
          record.admin_roles.push(role);
        }
        return { ok: true, on: record.admin_roles.includes(role) };
      });
      return result.ok ? `That role ${result.on ? "is now" : "is no longer"} a Spacecoin admin.` : refusalText(result);
    }
    default:
      return USAGE;
  }
}
