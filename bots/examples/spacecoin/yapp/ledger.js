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
  /** Rows a published state carries (the bot's; a page host is bound by STATE_BUDGET). */
  MAX_PAGE_ACCOUNTS: 60,
  /** The page host's whole state, at its largest, stays within this many bytes (16 KB updates). */
  STATE_BUDGET: 15_000,
  /** Devices of one member whose requests a page host tracks. */
  MAX_DEVICES: 4,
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
export const MEMBER_KINDS = Object.freeze(["claim", "buy", "transfer"]);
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

export function buy(account, config, item, count = 1) {
  if (!ITEMS.includes(item)) return refuse("unknown_item");
  if (!isCount(count, 1, LIMITS.MAX_ITEMS)) return refuse("invalid");
  const cost = config.prices[item] * count;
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

/** One feed line: kind, the actor's address and name, an amount; no account id. */
export function feedEntry(kind, addr, name, amount, at) {
  return {
    k: kind,
    a: typeof addr === "string" ? addr.slice(0, 128) : "",
    n: cleanName(name),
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

/** The published state both referees write: `authority` says which one. */
export function stateUpdate({ authority, config, rows, feed, admins = [], seq, hk }) {
  return {
    v: VERSION,
    type: "state",
    kind: "state",
    authority,
    ...(hk ? { hk } : {}),
    seq,
    config: { claim_amount: config.claim_amount, cooldown_ms: config.cooldown_ms, prices: { ...config.prices } },
    rows,
    feed,
    admins,
  };
}

/** A published state read by a page, every field bounded; null when it is no state. */
export function readState(payload) {
  if (!payload || payload.v !== VERSION || payload.type !== "state") return null;
  if (payload.authority !== "bot" && payload.authority !== "page") return null;
  const rows = [];
  for (const row of Array.isArray(payload.rows) ? payload.rows : []) {
    if (rows.length >= LIMITS.MAX_PAGE_ACCOUNTS) break;
    if (!row || typeof row.a !== "string" || !row.a || row.a.length > 128) continue;
    const account = readAccount({ balance: row.b, elma: row.e, last_claim_ms: row.c });
    rows.push({
      a: row.a,
      n: cleanName(row.n),
      b: account.balance,
      e: account.elma,
      c: account.last_claim_ms,
      s: readSeen(row.s),
      r: readResult(row.r),
    });
  }
  const feed = [];
  for (const entry of Array.isArray(payload.feed) ? payload.feed : []) {
    if (feed.length >= LIMITS.MAX_FEED) break;
    if (!entry || typeof entry.k !== "string") continue;
    feed.push(feedEntry(entry.k.slice(0, 16), entry.a, entry.n, entry.x, entry.at));
  }
  const admins = (Array.isArray(payload.admins) ? payload.admins : [])
    .filter((addr) => typeof addr === "string" && addr.length > 0 && addr.length <= 128)
    .slice(0, 16);
  return {
    authority: payload.authority,
    hk: typeof payload.hk === "string" && /^[0-9a-f]{1,32}$/.test(payload.hk) ? payload.hk : null,
    seq: isCount(payload.seq, 0, Number.MAX_SAFE_INTEGER) ? payload.seq : 0,
    config: readConfig(payload.config),
    rows,
    feed,
    admins,
  };
}

/** Per device of a member, the sequence of the last request applied: `{device: sequence}`. */
export function readSeen(value) {
  const seen = {};
  if (!value || typeof value !== "object" || Array.isArray(value)) return seen;
  for (const [device, sequence] of Object.entries(value)) {
    if (Object.keys(seen).length >= LIMITS.MAX_DEVICES) break;
    if (/^[0-9a-zA-Z_-]{1,16}$/.test(device) && isCount(sequence, 0, Number.MAX_SAFE_INTEGER)) {
      seen[device] = sequence;
    }
  }
  return seen;
}

/** The last answer the page host gave one member: kind, outcome, the request's sequence. */
export function readResult(value) {
  if (!value || typeof value !== "object" || typeof value.k !== "string") return null;
  return {
    k: value.k.slice(0, 16),
    ok: value.ok === true,
    c: typeof value.c === "string" ? value.c.slice(0, 32) : "",
    w: isCount(value.w, 0, Number.MAX_SAFE_INTEGER) ? value.w : 0,
    q: isCount(value.q, 0, Number.MAX_SAFE_INTEGER) ? value.q : 0,
    d: typeof value.d === "string" ? value.d.slice(0, 16) : "",
  };
}
