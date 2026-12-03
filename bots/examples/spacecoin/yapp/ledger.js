// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Spacecoin's rules, shared by the bot referee (spacecoin-bot.mjs) and the in-page host referee
// (host.js): one codebase, one set of rules. Everything is an integer, bounded and deterministic:
// the same accounts, action and `now` always give the same result. An action changes the
// objects it is given only when it succeeds.

export const VERSION = 1;

export const LIMITS = Object.freeze({
  /** Largest single amount (claim reward, transfer, grant). */
  MAX_AMOUNT: 1_000_000,
  /** Largest balance an account can hold. */
  MAX_BALANCE: 1_000_000_000,
  /** Most elma one purchase buys, and most one account holds. */
  MAX_ITEMS: 100,
  MAX_INVENTORY: 1_000_000,
  /** Largest price. */
  MAX_PRICE: 1_000_000,
  /** Longest claim cooldown, in minutes (one day). */
  MAX_COOLDOWN_MIN: 1_440,
  /** One update stays within this many bytes (the bridge takes 16,000). */
  UPDATE_BUDGET: 15_000,
  /** Requests a page host answers in one pass, and at most this many of one sender's. */
  MAX_PER_PASS: 32,
  MAX_PER_SENDER: 4,
  /** Feed entries the state keeps. */
  MAX_FEED: 8,
  /** A display name is cut to this many characters. */
  MAX_NAME: 24,
});

export const ITEMS = Object.freeze(["elma"]);

export const DEFAULT_CONFIG = Object.freeze({
  claim_amount: 10,
  cooldown_ms: 5 * 60 * 1000,
  prices: Object.freeze({ elma: 25 }),
});

/** The request kinds a member may send; admin kinds need the admin right. */
export const MEMBER_KINDS = Object.freeze(["balance", "claim", "buy", "transfer"]);
export const ADMIN_KINDS = Object.freeze(["grant", "reset", "price", "cooldown", "admin"]);

export function isCount(value, min, max) {
  return Number.isSafeInteger(value) && value >= min && value <= max;
}

export function cleanName(value) {
  if (typeof value !== "string") return "";
  // Control, invisible and bidirectional characters and lone surrogates out (a lone surrogate
  // would cost six bytes in JSON); cut by code point.
  const kept = [
    ...value.replace(
      /[\u0000-\u001f\u007f-\u009f​-‏‪-‮⁦-⁩]|[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/g,
      ""
    ),
  ];
  return kept.slice(0, LIMITS.MAX_NAME).join("").trim();
}

export function newConfig() {
  return {
    claim_amount: DEFAULT_CONFIG.claim_amount,
    cooldown_ms: DEFAULT_CONFIG.cooldown_ms,
    prices: { ...DEFAULT_CONFIG.prices },
  };
}

/** A config read from storage or a published state, every field bounded. */
export function readConfig(value) {
  const config = newConfig();
  if (!value || typeof value !== "object") return config;
  if (isCount(value.claim_amount, 1, LIMITS.MAX_AMOUNT)) config.claim_amount = value.claim_amount;
  if (isCount(value.cooldown_ms, 0, LIMITS.MAX_COOLDOWN_MIN * 60_000)) config.cooldown_ms = value.cooldown_ms;
  for (const item of ITEMS) {
    const price = value.prices?.[item];
    if (isCount(price, 0, LIMITS.MAX_PRICE)) config.prices[item] = price;
  }
  return config;
}

export function newAccount() {
  return { balance: 0, elma: 0, last_claim_ms: 0 };
}

/** An account read from storage or a published state, every field bounded. */
export function readAccount(value) {
  const account = newAccount();
  if (!value || typeof value !== "object") return account;
  if (isCount(value.balance, 0, LIMITS.MAX_BALANCE)) account.balance = value.balance;
  if (isCount(value.elma, 0, LIMITS.MAX_INVENTORY)) account.elma = value.elma;
  if (isCount(value.last_claim_ms, 0, Number.MAX_SAFE_INTEGER)) account.last_claim_ms = value.last_claim_ms;
  return account;
}

function refuse(code, extra = {}) {
  return { ok: false, code, ...extra };
}

/** Milliseconds until `account` may claim again at `now` (0: now). */
export function claimWait(account, config, now) {
  if (!account.last_claim_ms) return 0;
  const due = account.last_claim_ms + config.cooldown_ms;
  return due > now ? due - now : 0;
}

export function claim(account, config, now) {
  if (!isCount(now, 0, Number.MAX_SAFE_INTEGER)) return refuse("invalid");
  const wait = claimWait(account, config, now);
  if (wait > 0) return refuse("cooldown", { wait_ms: wait });
  if (account.balance + config.claim_amount > LIMITS.MAX_BALANCE) return refuse("balance_full");
  account.balance += config.claim_amount;
  account.last_claim_ms = now;
  return { ok: true, amount: config.claim_amount, balance: account.balance };
}

/**
 * `count` of `item` at the current price; `maxCost`, when given, is what the member agreed to
 * pay: a higher price refuses (`price_changed`), nothing is bought.
 */
export function buy(account, config, item, count = 1, maxCost = undefined) {
  if (!ITEMS.includes(item)) return refuse("unknown_item");
  if (!isCount(count, 1, LIMITS.MAX_ITEMS)) return refuse("invalid");
  const cost = config.prices[item] * count;
  if (maxCost !== undefined && !(isCount(maxCost, 0, Number.MAX_SAFE_INTEGER) && cost <= maxCost)) {
    return refuse("price_changed", { cost });
  }
  if (account.balance < cost) {
    return refuse("insufficient", { need: cost, balance: account.balance });
  }
  if (account[item] + count > LIMITS.MAX_INVENTORY) return refuse("inventory_full");
  account.balance -= cost;
  account[item] += count;
  return { ok: true, item, count, cost, balance: account.balance, [item]: account[item] };
}

/** `from` pays `to`; `from` and `to` must be different objects (two accounts). */
export function transfer(from, to, amount) {
  if (from === to) return refuse("self");
  if (!isCount(amount, 1, LIMITS.MAX_AMOUNT)) return refuse("invalid");
  if (from.balance < amount) return refuse("insufficient", { need: amount, balance: from.balance });
  if (to.balance + amount > LIMITS.MAX_BALANCE) return refuse("balance_full");
  from.balance -= amount;
  to.balance += amount;
  return { ok: true, amount, balance: from.balance };
}

export function grant(to, amount) {
  if (!isCount(amount, 1, LIMITS.MAX_AMOUNT)) return refuse("invalid");
  if (to.balance + amount > LIMITS.MAX_BALANCE) return refuse("balance_full");
  to.balance += amount;
  return { ok: true, amount, balance: to.balance };
}

export function reset(account) {
  account.balance = 0;
  account.elma = 0;
  account.last_claim_ms = 0;
  return { ok: true };
}

export function setPrice(config, item, price) {
  if (!ITEMS.includes(item)) return refuse("unknown_item");
  if (!isCount(price, 0, LIMITS.MAX_PRICE)) return refuse("invalid");
  config.prices[item] = price;
  return { ok: true, item, price };
}

export function setCooldown(config, minutes) {
  if (!isCount(minutes, 0, LIMITS.MAX_COOLDOWN_MIN)) return refuse("invalid");
  config.cooldown_ms = minutes * 60_000;
  return { ok: true, minutes };
}

/** One feed line: kind, an amount, when. Anonymous: no address, name or account id. */
export function feedEntry(kind, amount, at) {
  return {
    k: typeof kind === "string" ? kind.slice(0, 16) : "",
    x: isCount(amount, 0, LIMITS.MAX_BALANCE) ? amount : 0,
    at: isCount(at, 0, Number.MAX_SAFE_INTEGER) ? at : 0,
  };
}

export function pushFeed(feed, entry) {
  feed.push(entry);
  if (feed.length > LIMITS.MAX_FEED) feed.splice(0, feed.length - LIMITS.MAX_FEED);
}

/** `m:ss` of a wait, for people. */
export function formatWait(ms) {
  const seconds = Math.ceil(Math.max(0, ms) / 1000);
  const minutes = Math.floor(seconds / 60);
  return `${minutes}:${String(seconds % 60).padStart(2, "0")}`;
}

/** A wallet code: the first 12 characters of a member's card address, which they show others. */
export function walletCode(addr) {
  return typeof addr === "string" ? addr.slice(0, WALLET_CODE_LENGTH) : "";
}

export const WALLET_CODE_LENGTH = 12;

/** Whether `code` is a well-formed wallet code (12 hex characters). */
export function isWalletCode(code) {
  return typeof code === "string" && /^[0-9a-f]{12}$/.test(code);
}

/**
 * The bot's public card update: prices, the cooldown and a few recent lines, fixed in size.
 * No balance and no per-member table is ever published; members ask for their own.
 */
export function infoUpdate({ config, feed, seq }) {
  return {
    v: VERSION,
    type: "info",
    kind: "info",
    seq,
    config: { claim_amount: config.claim_amount, cooldown_ms: config.cooldown_ms, prices: { ...config.prices } },
    feed: feed.slice(-LIMITS.MAX_FEED),
  };
}

/** A card update read by a page, bounded; null when it is no info update. */
export function readInfo(payload) {
  if (!payload || payload.v !== VERSION || payload.type !== "info") return null;
  const feed = [];
  for (const entry of Array.isArray(payload.feed) ? payload.feed : []) {
    if (feed.length >= LIMITS.MAX_FEED) break;
    if (!entry || typeof entry.k !== "string") continue;
    feed.push(feedEntry(entry.k, entry.x, entry.at));
  }
  return {
    seq: isCount(payload.seq, 0, Number.MAX_SAFE_INTEGER) ? payload.seq : 0,
    config: readConfig(payload.config),
    feed,
  };
}

/** One member's answer: what concerns them only (never anyone else's balance). */
export function readAnswer(value) {
  if (!value || typeof value !== "object") return null;
  const answer = {
    id: typeof value.id === "string" ? value.id.slice(0, 32) : "",
    kind: typeof value.kind === "string" ? value.kind.slice(0, 16) : "",
    ok: value.ok === true,
    code: typeof value.code === "string" ? value.code.slice(0, 32) : "",
    wait_ms: isCount(value.wait_ms, 0, Number.MAX_SAFE_INTEGER) ? value.wait_ms : 0,
  };
  for (const field of ["balance", "elma", "amount", "need", "cost"]) {
    if (isCount(value[field], 0, Number.MAX_SAFE_INTEGER)) answer[field] = value[field];
  }
  if (typeof value.to_name === "string") answer.to_name = cleanName(value.to_name);
  if (isWalletCode(value.to_code)) answer.to_code = value.to_code;
  if (typeof value.token === "string") answer.token = value.token.slice(0, 32);
  if (value.config) answer.config = readConfig(value.config);
  return answer;
}
