#!/usr/bin/env node
// Spacecoin: a Space's coin ledger, refereed by the bot. `/coin start` posts the Spacecoin Yapp;
// members claim, shop and pay through the card (Yapp host calls) or `/coin` commands. Both reach
// the same ledger in the bot's kv and every change republishes the card's state.
//
// The rules are the Yapp's own (yapp/ledger.js), the same ones a person's page uses when a person
// hosts the card. The bot is the only authority: the page renders only the deployer's state.
//
// `/coin` is for everyone; `/coinadmin` (grant, reset, price, cooldown, a new card) is marked
// `admin` and `destructive`: the host lets only the Space owner or an Admin type it, and the
// bot's AI agent never runs it. A `/coin transfer` or `/coin buy` the AI ran for a member
// (`via: "ai"`) moves nothing until that member presses Confirm on the bot's card. Command
// answers go to the invoker alone (ephemeral); nobody can ask for another member's balance, and
// the card's lines name no one.
//
// kv layout (per Space; nothing published carries an account id):
// A key is at most 128 bytes (the host's limit), so a Space is named by the first 24 hex
// characters of its id (<s>) and a card instance by its first 16 (<inst>):
//   sc:<s>                the Space's config, card, feed (a few recent lines), seq
//   sc:<s>:w:<inst>:<addr>   which account a card address (wallet code: its first 12) is
//   sc:<s>:a:<acct>       one member's account: balance, elma, last claim, card address, name
//   sc:i:<instance>       which Space a card belongs to (the full ids)
//   scj:<s>               a change of several accounts, written first as one record (journal)
//   scp:<nonce>           a confirmation waiting for its member (the AI's card or the Yapp's
//                         transfer); scpi:<s>:<acct> its id: one per member, a newer one
//                         replaces it, expired ones are swept at every new one

import { randomBytes } from "node:crypto";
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
  infoUpdate,
  isWalletCode,
  transfer,
  WALLET_CODE_LENGTH,
} from "./yapp/ledger.js";

const HEX = /^@?([0-9a-f]{64})$/;
const CONFIRM_MS = 10 * 60 * 1000;

const COMMANDS = [
  { name: "coin", description: "Spacecoin: start, balance, claim, transfer, buy elma" },
  {
    name: "coinadmin",
    description: "Spacecoin admin: grant, reset, price, cooldown, start a new card",
    admin: true,
    destructive: true,
  },
];

const USAGE = "Usage: /coin start | balance | claim | transfer @user <amount> | buy elma [n]";
const ADMIN_USAGE =
  "Usage: /coinadmin grant @user <amount> | reset @user | price elma <n> | cooldown <minutes> | start";

const bot = createBot();
const locks = new Map();
// Commands and presses wait until a restart finished its journals.
let resumed;
const ready = new Promise((resolve) => { resumed = resolve; });

bot.on("hello", async () => {
  await bot.registerCommands(COMMANDS);
  await resume();
  resumed();
});

bot.on("command", async (event) => {
  if (event.name !== "coin" && event.name !== "coinadmin") return;
  await ready;
  try {
    const answer = event.name === "coin" ? await command(event) : await adminCommand(event);
    if (typeof answer === "string") {
      await tell(event, answer);
    } else {
      await bot.send({ space: event.space, channel: event.channel, thread: event.thread ?? undefined,
        replyTo: event.message?.id, ...answer });
    }
  } catch (error) {
    if (error?.code === "rate_limited") return;
    await tell(event, `Spacecoin could not do that (${error?.code ?? "internal"}).`).catch(() => {});
  }
});

/** A command's answer, for its invoker alone: the server sends it as a DM to them. */
function tell(event, text) {
  return bot.send({
    space: event.space,
    channel: event.channel,
    thread: event.thread ?? undefined,
    replyTo: event.message?.id,
    text,
    ephemeral: true,
  });
}

bot.onComponent("sc:", async (interaction) => {
  await ready;
  return confirmPressed(interaction);
});

// ---------------------------------------------------------------------------------------------
// Storage

/** The start of an id that names it in a kv key (idempotent: a short id stays as it is). */
function short(id, length = 24) {
  return String(id).slice(0, length);
}

function spaceKey(space) {
  return `sc:${short(space)}`;
}
function accountKey(space, account) {
  return `sc:${short(space)}:a:${account}`;
}
function instanceKey(instance) {
  return `sc:i:${instance}`;
}
function journalKey(space) {
  return `scj:${short(space)}`;
}
function pendingKey(nonce) {
  return `scp:${nonce}`;
}
function pendingIndexKey(space, account) {
  return `scpi:${short(space)}:${account}`;
}

async function loadSpace(space) {
  const held = await bot.kv.get(spaceKey(space));
  return {
    v: 1,
    space,
    config: readConfig(held?.config ?? newConfig()),
    instance: typeof held?.instance === "string" ? held.instance : null,
    channel: typeof held?.channel === "string" ? held.channel : null,
    message_id: typeof held?.message_id === "string" ? held.message_id : null,
    feed: (Array.isArray(held?.feed) ? held.feed.slice(-LIMITS.MAX_FEED) : []).map((entry) =>
      feedEntry(entry?.k, entry?.x, entry?.at)),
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

function walletKey(space, instance, addr) {
  return `sc:${short(space)}:w:${short(instance, 16)}:${addr}`;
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
    const addrs = new Map([...loaded].map(([account, held]) => [account, held.addr]));
    const result = await work(record, loaded);
    // A card address seen for the first time becomes findable by its wallet code.
    for (const [account, held] of loaded) {
      if (held.addr && held.addr !== addrs.get(account) && held.addr_instance) {
        await bot.kv.set(walletKey(space, held.addr_instance, held.addr), { v: 1, account });
        if (!result.ok) await saveAccount(space, account, held);
      }
    }
    if (result.ok) {
      // Several accounts change as one: the journal is the one write that commits them; a
      // restart finishes a journal it finds (resumeJournals).
      const journal = loaded.size > 1;
      if (journal) {
        await bot.kv.set(journalKey(space), { v: 1, accounts: Object.fromEntries(loaded) });
      }
      for (const [account, held] of loaded) {
        await saveAccount(space, account, held);
      }
      if (journal) await bot.kv.delete(journalKey(space));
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
    if (result.ok) pushFeed(record.feed, feedEntry("claim", result.amount, now));
    return { ...result, elma: held.elma };
  });
}

async function opBuy(space, account, item, count, now, who = {}, maxCost = undefined) {
  return mutate(space, [account], async (record, loaded) => {
    const held = loaded.get(account);
    learn(held, record.instance, who.addr, who.name);
    const result = buy(held, record.config, item, count, maxCost);
    if (result.ok) pushFeed(record.feed, feedEntry("buy", count, now));
    return result;
  });
}

async function opTransfer(space, from, to, amount, now, who = {}) {
  if (from === to) return { ok: false, code: "self" };
  return mutate(space, [from, to], async (record, loaded) => {
    const payer = loaded.get(from);
    learn(payer, record.instance, who.addr, who.name);
    const result = transfer(payer, loaded.get(to), amount);
    if (result.ok) pushFeed(record.feed, feedEntry("transfer", amount, now));
    return result;
  });
}

async function opGrant(space, to, amount, now) {
  return mutate(space, [to], async (record, loaded) => {
    const held = loaded.get(to);
    const result = grant(held, amount);
    if (result.ok) pushFeed(record.feed, feedEntry("grant", amount, now));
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

/** The card's public update: prices, the cooldown and a few recent lines; never balances. */
async function publish(record) {
  if (!record.instance) return;
  try {
    await bot.updateYapp(record.instance, infoUpdate({ config: record.config, feed: record.feed, seq: record.seq }));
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
  await resumeJournals();
  await sweepConfirmations();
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

/** Drops every confirmation whose ten minutes are over (and its member's index). */
async function sweepConfirmations() {
  const now = Date.now();
  let after;
  for (;;) {
    const page = await bot.kv.list({ prefix: "scp:", after, limit: 200 });
    for (const key of page.keys) {
      const held = await bot.kv.get(key);
      if (held?.v === 1 && Number.isFinite(held.expires_ms) && held.expires_ms > now) continue;
      await bot.kv.delete(key);
      if (held?.space && held?.invoker) {
        const index = pendingIndexKey(held.space, held.invoker);
        if ((await bot.kv.get(index))?.nonce === key.slice(4)) await bot.kv.delete(index);
      }
    }
    if (!page.next) return;
    after = page.next;
  }
}

/** Finishes every journal a crash left: its accounts are written again, then it goes. */
async function resumeJournals() {
  for (;;) {
    const page = await bot.kv.list({ prefix: "scj:", limit: 200 });
    if (page.keys.length === 0) return;
    for (const key of page.keys) {
      const journal = await bot.kv.get(key);
      const space = key.slice(4);
      for (const [account, held] of Object.entries(journal?.accounts ?? {})) {
        if (HEX.test(account)) await saveAccount(space, account, held);
      }
      await bot.kv.delete(key);
    }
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
  // Every answer concerns the caller only: its own balance, cooldown and result.
  const mine = async (interaction, result) => {
    const record = await loadSpace(space);
    const held = await loadAccount(space, interaction.sender);
    return {
      ...result,
      balance: held.balance,
      elma: held.elma,
      wait_ms: result.wait_ms ?? claimWait(held, record.config, Date.now()),
      config: record.config,
    };
  };
  card.handle(
    "info",
    async (interaction) => answer(interaction, { spacecoin: 1, ...(await mine(interaction, { ok: true })) }),
    { params: EMPTY, cooldownMs: 500 }
  );
  card.handle(
    "claim",
    async (interaction) => answer(interaction, await mine(interaction, await opClaim(space, interaction.sender, Date.now(), who(interaction)))),
    { params: EMPTY, cooldownMs: 500 }
  );
  card.handle(
    "buy",
    async (interaction) => {
      const { item = "elma", n = 1, max_cost: maxCost } = interaction.params ?? {};
      const bought = await opBuy(space, interaction.sender, item, n, Date.now(), who(interaction), maxCost);
      await answer(interaction, await mine(interaction, bought));
    },
    {
      params: {
        type: "object",
        properties: { item: { type: "string" }, n: { type: "integer" }, max_cost: { type: "integer" } },
        required: [],
        additionalProperties: false,
      },
      cooldownMs: 500,
    }
  );
  // A transfer from the card is asked, then confirmed: the member sees the recipient's current
  // name and the amount first.
  card.handle(
    "transfer",
    async (interaction) => {
      const { to, amount } = interaction.params ?? {};
      if (!Number.isSafeInteger(amount) || amount < 1 || amount > LIMITS.MAX_AMOUNT) {
        return answer(interaction, { ok: false, code: "invalid" });
      }
      const target = await accountByCode(space, instance, to);
      if (!target || target === interaction.sender) return answer(interaction, { ok: false, code: "unknown_member" });
      const name = await memberName(space, target);
      if (name === null) return answer(interaction, { ok: false, code: "unknown_member" });
      const token = await putPending(space, interaction.sender, {
        name: "", card: true, action: { kind: "transfer", to: target, amount },
      });
      await answer(interaction, { ok: true, token, amount, to_name: name, to_code: to });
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
  card.handle(
    "confirm",
    async (interaction) => {
      const token = String(interaction.params?.token ?? "");
      // Only a confirmation this card's transfer made, in this Space.
      const decided = await takePending(token, interaction.sender, (held) =>
        held.card === true && held.space === space && held.action?.kind === "transfer");
      if (!decided.pending) return answer(interaction, { ok: false, code: decided.code });
      const { action } = decided.pending;
      const result = await opTransfer(space, interaction.sender, action.to, action.amount, Date.now(), who(interaction));
      const toCode = (await loadAccount(space, action.to)).addr?.slice(0, WALLET_CODE_LENGTH) ?? "";
      await answer(interaction, await mine(interaction, {
        ...result, to_name: (await memberName(space, action.to)) ?? "", ...(toCode ? { to_code: toCode } : {}),
      }));
    },
    {
      params: {
        type: "object",
        properties: { token: { type: "string" } },
        required: ["token"],
        additionalProperties: false,
      },
      cooldownMs: 500,
    }
  );
}

/** The account behind a wallet code (the first 8 characters of a card address it showed). */
async function accountByCode(space, instance, code) {
  if (!isWalletCode(code)) return null;
  const page = await bot.kv.list({ prefix: walletKey(space, instance, code), limit: 2 });
  if (page.keys.length !== 1) return null;
  return (await bot.kv.get(page.keys[0]))?.account ?? null;
}

/** A member's current display name; null for an account that is not a member. */
async function memberName(space, account) {
  try {
    const { member } = await bot.getMember({ space, account });
    return cleanName(member.name) || "a member without a name";
  } catch {
    return null;
  }
}

/**
 * A new confirmation for `invoker` in `space`: one per member, so a newer one replaces the older
 * (the index names it), and every write first sweeps the expired ones. Answers its nonce.
 */
async function putPending(space, invoker, record) {
  const nonce = randomBytes(12).toString("hex");
  const index = pendingIndexKey(space, invoker);
  await withLocks([index], async () => {
    await sweepConfirmations();
    const previous = await bot.kv.get(index);
    if (typeof previous?.nonce === "string") await bot.kv.delete(pendingKey(previous.nonce));
    await bot.kv.set(pendingKey(nonce), { v: 1, space, invoker, ...record, expires_ms: Date.now() + CONFIRM_MS });
    await bot.kv.set(index, { v: 1, nonce });
  });
  return nonce;
}

/**
 * Takes a waiting confirmation for `sender`, once: under its lock it is read and spent before
 * anything moves, so two presses at once decide once. `fits(held)` says whether this path may
 * decide it (a card's confirm, a button); one that does not stays untouched.
 */
async function takePending(nonce, sender, fits) {
  if (!/^[0-9a-f]{24}$/.test(nonce)) return { code: "invalid" };
  return withLocks([pendingKey(nonce)], async () => {
    const held = await bot.kv.get(pendingKey(nonce));
    if (!held || held.v !== 1) return { code: "expired", answer: "This was already decided or has expired." };
    if (sender !== held.invoker) return { code: "forbidden", answer: "Only the member it is for can confirm this." };
    if (!fits(held)) return { code: "invalid", answer: "This card is no longer valid." };
    await bot.kv.delete(pendingKey(nonce));
    const index = pendingIndexKey(held.space, held.invoker);
    if ((await bot.kv.get(index))?.nonce === nonce) await bot.kv.delete(index);
    if (Date.now() > held.expires_ms) return { code: "expired", answer: "This has expired. Nothing moved." };
    return { pending: held };
  });
}

// ---------------------------------------------------------------------------------------------
// Commands

/** A 64-hex id in a token (an `@` in front is fine). */
function hexArg(token) {
  const match = typeof token === "string" ? HEX.exec(token.trim().toLowerCase()) : null;
  return match ? match[1] : null;
}

/**
 * The member a token names: a 64-hex account id, or for a typed `@Name` the event's next
 * mention (the app resolves a typed mention; the text keeps only the name). A command the AI
 * ran (`via: "ai"`) takes ids only: a mention's position is the member's own message, not the
 * command line the AI wrote.
 */
function memberArgOf(event) {
  const mentioned =
    event.via === "ai"
      ? []
      : (Array.isArray(event.mentions?.users) ? event.mentions.users : []).filter(
          (account) => typeof account === "string" && HEX.test(account) && account !== bot.account
        );
  return (token) => hexArg(token) ?? (String(token ?? "").startsWith("@") ? mentioned.shift() ?? null : null);
}

function intArg(token) {
  if (typeof token !== "string" || !/^\d{1,9}$/.test(token)) return null;
  return Number(token);
}

/** The Space owner or an Admin now (the host checks `/coinadmin` too; this is a second look). */
async function isAdmin(space, account) {
  if (typeof account !== "string") return false;
  try {
    const { member } = await bot.getMember({ space, account });
    return member.owner === true || member.admin === true;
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
    case "price_changed":
      return `The price changed (${result.cost} coins now): nothing was bought.`;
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
      if (record.instance) return "Spacecoin already runs in this Space; an admin can post a new card with /coinadmin start.";
      await start(event);
      return "Spacecoin is ready: claim coins in the card.";
    }
    case "balance": {
      // Only one's own, and only to oneself (the answer is ephemeral).
      if (tokens.length) return USAGE;
      const held = await loadAccount(space, invoker);
      return `You have ${held.balance} coins and ${held.elma} elma.`;
    }
    case "claim": {
      const result = await opClaim(space, invoker, now, { name });
      return result.ok ? `+${result.amount} coins: you have ${result.balance}.` : refusalText(result);
    }
    case "transfer": {
      const to = memberArg(tokens[0]);
      const amount = intArg(tokens[1]);
      if (!to || amount === null) return USAGE;
      const action = { kind: "transfer", to, amount };
      if (event.via === "ai") return askConfirm(event, action, "");
      return runAction(space, invoker, action, now, name);
    }
    case "buy": {
      if ((tokens[0] ?? "").toLowerCase() !== "elma") return USAGE;
      const count = tokens.length > 1 ? intArg(tokens[1]) : 1;
      if (count === null) return USAGE;
      const action = { kind: "buy", item: "elma", n: count };
      if (event.via === "ai") {
        // The card names the cost now; a higher price at the press refuses.
        const cost = (await loadSpace(space)).config.prices.elma * count;
        return askConfirm(event, { ...action, max_cost: cost }, `buy ${count} elma for ${cost} coins`);
      }
      return runAction(space, invoker, action, now, name);
    }
    default:
      return USAGE;
  }
}

/** A value-moving action: `transfer` or `buy`, for `invoker`, answered in words. */
async function runAction(space, invoker, action, now, name) {
  if (action.kind === "transfer") {
    const result = await opTransfer(space, invoker, action.to, action.amount, now, { name });
    return result.ok ? `Sent ${action.amount} coins: you have ${result.balance}.` : refusalText(result);
  }
  const result = await opBuy(space, invoker, "elma", action.n, now, { name }, action.max_cost);
  return result.ok
    ? `Bought ${action.n} elma for ${result.cost}: ${result.balance} coins and ${result.elma} elma.`
    : refusalText(result, ` Buy 1 to ${LIMITS.MAX_ITEMS} at a time.`);
}

/**
 * The AI ran a value-moving command for a member: nothing moves until that member presses
 * Confirm on this card. One waiting confirmation per member (a newer one replaces it), ten
 * minutes to press.
 */
async function askConfirm(event, action, what) {
  const invoker = event.invoker.account;
  if (action.kind === "transfer") {
    // The card names the recipient as members know them now; a non-member gets nothing.
    let member;
    try {
      ({ member } = await bot.getMember({ space: event.space, account: action.to }));
    } catch {
      return "That account is not a member of this Space; nothing was sent.";
    }
    // The name and the account's handle (the start of its id): a lookalike name shows.
    const handle = `@${action.to.slice(0, 12)}`;
    what = `send ${action.amount} coins to ${cleanName(member.name) || "a member without a name"} (${handle})`;
  }
  const nonce = await putPending(event.space, invoker, {
    channel: event.channel, name: event.invoker.name ?? "", action,
  });
  return {
    text: `An AI asked to ${what} for you. Nothing moves until you confirm; only you can.`,
    components: [{ buttons: [
      { label: "Confirm", style: "success", custom_id: `sc:ok:${nonce}` },
      { label: "Cancel", style: "secondary", custom_id: `sc:no:${nonce}` },
    ] }],
  };
}

/** A press on a confirmation card: only its member, once, before it expires. */
async function confirmPressed(interaction) {
  const [, verb, nonce] = String(interaction.customId ?? "").split(":");
  if (!/^[0-9a-f]{24}$/.test(nonce ?? "") || (verb !== "ok" && verb !== "no")) {
    return interaction.reply({ ephemeral: "This card is no longer valid." });
  }
  // Only a confirmation the AI's card made: a Yapp transfer's is confirmed in the Yapp.
  const decided = await takePending(nonce, interaction.sender, (held) => held.card !== true);
  if (!decided.pending) return interaction.reply({ ephemeral: decided.answer ?? "This card is no longer valid." });
  const pending = decided.pending;
  if (verb === "no") return interaction.reply({ ephemeral: "Cancelled. Nothing moved." });
  const text = await runAction(pending.space, pending.invoker, pending.action, Date.now(), pending.name);
  return interaction.reply({ ephemeral: text });
}

async function adminCommand(event) {
  const space = event.space;
  const invoker = event.invoker?.account;
  const tokens = String(event.args ?? "").trim().split(/\s+/).filter(Boolean);
  const action = (tokens.shift() ?? "").toLowerCase();
  // The host lets only the Space owner or an Admin type /coinadmin, and the AI never runs it.
  if (event.via === "ai" || !(await isAdmin(space, invoker))) {
    return "Only the Space owner or an Admin can do that, by typing it.";
  }
  if (action === "start") {
    await start(event);
    return "A new Spacecoin card is ready.";
  }
  return admin(space, action, tokens, Date.now(), memberArgOf(event));
}

async function admin(space, action, tokens, now, memberArg) {
  switch (action) {
    case "grant": {
      const to = memberArg(tokens[0]);
      const amount = intArg(tokens[1]);
      if (!to || amount === null) return ADMIN_USAGE;
      const result = await opGrant(space, to, amount, now);
      return result.ok ? `Granted ${amount}: they have ${result.balance}.` : refusalText(result);
    }
    case "reset": {
      const to = memberArg(tokens[0]);
      if (!to) return ADMIN_USAGE;
      await opReset(space, to);
      return "Their coins and elma are reset.";
    }
    case "price": {
      const price = intArg(tokens[1]);
      if ((tokens[0] ?? "").toLowerCase() !== "elma" || price === null) return ADMIN_USAGE;
      const result = await opConfig(space, (record) => setPrice(record.config, "elma", price));
      return result.ok ? `Elma now costs ${price}.` : refusalText(result);
    }
    case "cooldown": {
      const minutes = intArg(tokens[0]);
      if (minutes === null) return ADMIN_USAGE;
      const result = await opConfig(space, (record) => setCooldown(record.config, minutes));
      return result.ok ? `Claims now wait ${minutes} min.` : refusalText(result, ` 0 to ${LIMITS.MAX_COOLDOWN_MIN}.`);
    }
    default:
      return ADMIN_USAGE;
  }
}
