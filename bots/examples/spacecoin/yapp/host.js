// MIT License. Copyright (c) 2026 Yappers contributors.
//
// The in-page host referee: when a person (not a bot) deploys Spacecoin, one page of theirs is
// the authority (mode 0, no bot). Members send request updates; the host page applies them with
// the shared rules (ledger.js) in the order its device stored them, and publishes the whole
// ledger as one `state` update. Every page renders only the elected host's published state.
//
// - One device hosts. The bridge does not tell a page which device it runs on, so the hosting
//   page keeps a random host key in its own device's storage and stamps every state with it
//   (`hk`). The host is the key of the deployer's first state (lowest `seq`, then lowest `hk`):
//   the deployer's other devices hold no such key and only read ("open it on the device that
//   posted it"); two devices that raced to host settle on the same one.
// - Replays are safe: each member's row keeps, per device (the host-verified sender device, cut
//   to 16 characters), the sequence of the last request applied (`s`); the bridge's sequence is
//   per device, so a member's two devices never shadow each other. At most MAX_DEVICES devices
//   per member; a further device's requests are not applied.
// - One request per member and kind per pass: extra ones are skipped, so members cannot flood
//   the host. Pages also send one at a time per kind.
// - Time is the host's own clock when it applies a request: a claim queued while the host was
//   away is judged when the host opens the Yapp again.
// - The state stays one update: a new member is refused `full` when the state, with every row,
//   feed line and admin at its largest, would pass STATE_BUDGET bytes.

import {
  ADMIN_KINDS,
  ITEMS,
  LIMITS,
  MEMBER_KINDS,
  VERSION,
  buy,
  claim,
  cleanName,
  feedEntry,
  grant,
  isCount,
  newConfig,
  newAccount,
  pushFeed,
  readAccount,
  readState,
  reset,
  setCooldown,
  setPrice,
  stateUpdate,
  transfer,
} from "./ledger.js";

export const KINDS = Object.freeze([...MEMBER_KINDS, ...ADMIN_KINDS]);

/** The host-verified author of an update: address, device (cut to 16) and per-device sequence. */
export function senderOf(update) {
  const addr = update?.yappers?.sender?.addr;
  const device = update?.yappers?.sender?.device;
  const sequence = update?.yappers?.sequence;
  return {
    addr: typeof addr === "string" ? addr : "",
    device: typeof device === "string" && device ? device.slice(0, 16) : "-",
    sequence: isCount(sequence, 0, Number.MAX_SAFE_INTEGER) ? sequence : 0,
  };
}

/** A member's request update, bounded; null when the payload is no request. */
export function readRequest(payload) {
  if (!payload || payload.v !== VERSION || payload.type !== "req") return null;
  if (!KINDS.includes(payload.kind)) return null;
  const request = { kind: payload.kind, name: cleanName(payload.name) };
  if (typeof payload.item === "string" && ITEMS.includes(payload.item)) request.item = payload.item;
  if (isCount(payload.n, 0, LIMITS.MAX_PRICE)) request.n = payload.n;
  if (isCount(payload.amount, 0, LIMITS.MAX_AMOUNT)) request.amount = payload.amount;
  if (isCount(payload.minutes, 0, LIMITS.MAX_COOLDOWN_MIN)) request.minutes = payload.minutes;
  if (typeof payload.to === "string" && payload.to.length > 0 && payload.to.length <= 128) {
    request.to = payload.to;
  }
  if (typeof payload.on === "boolean") request.on = payload.on;
  return request;
}

/** A request payload a page sends. */
export function requestUpdate(kind, params, name) {
  return { v: VERSION, type: "req", kind, name: cleanName(name), ...params };
}

/** A new random host key (hex), for this device's storage. */
export function newHostKey() {
  const bytes = new Uint8Array(12);
  globalThis.crypto.getRandomValues(bytes);
  return [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** The better host claim of two `{seq, hk}`: the lower `seq`, then the lower `hk`. */
export function electHost(held, candidate) {
  if (!candidate?.hk) return held ?? null;
  if (!held) return { seq: candidate.seq, hk: candidate.hk };
  if (candidate.seq < held.seq || (candidate.seq === held.seq && candidate.hk < held.hk)) {
    return { seq: candidate.seq, hk: candidate.hk };
  }
  return held;
}

/** What a page renders from the deployer's states: the elected host's newest one. */
export class StateFold {
  constructor() {
    this.elected = null;
    this.latest = new Map(); // hk -> newest state
    this.bot = null;
  }

  /** One deployer update's payload; true when the rendered state changed. */
  add(payload) {
    const state = readState(payload);
    if (!state) return false;
    if (state.authority === "bot") {
      if (this.bot && state.seq < this.bot.seq) return false;
      this.bot = state;
      return true;
    }
    if (!state.hk) return false;
    const before = this.current();
    this.elected = electHost(this.elected, state);
    const held = this.latest.get(state.hk);
    if (!held || state.seq > held.seq) this.latest.set(state.hk, state);
    return this.current() !== before;
  }

  current() {
    if (this.bot) return this.bot;
    return this.elected ? this.latest.get(this.elected.hk) ?? null : null;
  }
}

/** The largest a published row can be for `addr`: every field at its bound. */
function largestRow(addr) {
  const device = "x".repeat(16);
  const seen = {};
  for (let index = 0; index < LIMITS.MAX_DEVICES; index += 1) seen[`${index}`.padStart(16, "x")] = Number.MAX_SAFE_INTEGER;
  return {
    a: addr,
    n: "\u{1F600}".repeat(LIMITS.MAX_NAME),
    b: LIMITS.MAX_BALANCE,
    e: LIMITS.MAX_INVENTORY,
    c: Number.MAX_SAFE_INTEGER,
    s: seen,
    r: { k: "transfer", ok: false, c: "x".repeat(32), w: Number.MAX_SAFE_INTEGER, q: Number.MAX_SAFE_INTEGER, d: device },
  };
}

const encoder = new TextEncoder();

/** Bytes of the largest state with rows for `addrs`: the bound a new member must fit. */
export function largestStateBytes(addrs) {
  const feed = [];
  for (let index = 0; index < LIMITS.MAX_FEED; index += 1) {
    feed.push({ k: "transfer", a: "x".repeat(128), n: "\u{1F600}".repeat(LIMITS.MAX_NAME), x: LIMITS.MAX_BALANCE, at: Number.MAX_SAFE_INTEGER });
  }
  const state = stateUpdate({
    authority: "page",
    hk: "x".repeat(32),
    config: {
      claim_amount: LIMITS.MAX_AMOUNT,
      cooldown_ms: LIMITS.MAX_COOLDOWN_MIN * 60_000,
      prices: Object.fromEntries(ITEMS.map((item) => [item, LIMITS.MAX_PRICE])),
    },
    rows: addrs.map(largestRow),
    feed,
    admins: Array.from({ length: 16 }, () => "x".repeat(128)),
    seq: Number.MAX_SAFE_INTEGER,
  });
  return encoder.encode(JSON.stringify(state)).length;
}

export class PageHost {
  /**
   * `deployer` is the host-verified deployer address (`webxdc.yappers.deployer`); `hostKey` the
   * key this device keeps for the card (newHostKey, in its own storage).
   */
  constructor(deployer, hostKey) {
    this.deployer = deployer;
    this.hostKey = hostKey;
    this.config = newConfig();
    this.accounts = new Map(); // addr -> {account, name, s: {device: sequence}, r}
    this.admins = [];
    this.feed = [];
    this.seq = 0;
    this.queue = [];
    this.elected = null;
  }

  /** Whether this page is the card's host: no other device's claim beats this one's. */
  hosting() {
    return !this.elected || this.elected.hk === this.hostKey;
  }

  isAdmin(addr) {
    return addr === this.deployer || this.admins.includes(addr);
  }

  /** Every update, in the order this device stored it. */
  receive(update) {
    const { addr, device, sequence } = senderOf(update);
    if (!addr) return;
    if (addr === this.deployer) {
      const state = readState(update?.payload);
      if (!state || state.authority !== "page" || !state.hk) return;
      this.elected = electHost(this.elected, state);
      // Only this device's newer own state restores: an echo of an older one never undoes
      // later work, and another device's state is never taken as this host's.
      if (state.hk === this.hostKey && state.seq > this.seq) this.restore(state);
      return;
    }
    const request = readRequest(update?.payload);
    if (!request) return;
    const held = this.accounts.get(addr);
    if (held && sequence <= (held.s[device] ?? 0)) return;
    this.queue.push({ addr, device, sequence, request });
  }

  restore(state) {
    this.config = state.config;
    this.admins = [...state.admins];
    this.feed = [...state.feed];
    this.seq = state.seq;
    this.accounts = new Map();
    for (const row of state.rows) {
      this.accounts.set(row.a, {
        account: readAccount({ balance: row.b, elma: row.e, last_claim_ms: row.c }),
        name: row.n,
        s: { ...row.s },
        r: row.r,
      });
    }
    // Requests a restored state already answered leave the queue.
    this.queue = this.queue.filter(({ addr, device, sequence }) => {
      const held = this.accounts.get(addr);
      return !held || sequence > (held.s[device] ?? 0);
    });
  }

  /** Requests waiting for the next pass. */
  pending() {
    return this.queue.length;
  }

  /** `addr`'s holder, a new one when the state at its largest still fits; null: full. */
  holder(addr, name) {
    let held = this.accounts.get(addr);
    if (!held) {
      if (largestStateBytes([...this.accounts.keys(), addr]) > LIMITS.STATE_BUDGET) return null;
      held = { account: newAccount(), name: "", s: {}, r: null };
      this.accounts.set(addr, held);
    }
    if (name) held.name = name;
    return held;
  }

  /** One action by `addr`, the shared rules applied at `now`. */
  apply(addr, request, now) {
    const kind = request.kind;
    if (ADMIN_KINDS.includes(kind) && !this.isAdmin(addr)) return { ok: false, code: "forbidden" };
    const actor = this.holder(addr, request.name);
    if (!actor) return { ok: false, code: "full" };
    const target = () => (request.to ? this.accounts.get(request.to) ?? null : null);
    let result;
    switch (kind) {
      case "claim":
        result = claim(actor.account, this.config, now);
        if (result.ok) pushFeed(this.feed, feedEntry("claim", addr, actor.name, result.amount, now));
        return result;
      case "buy": {
        const count = request.n ?? 1;
        result = buy(actor.account, this.config, request.item ?? "elma", count);
        if (result.ok) pushFeed(this.feed, feedEntry("buy", addr, actor.name, count, now));
        return result;
      }
      case "transfer": {
        const to = target();
        if (!to) return { ok: false, code: "unknown_member" };
        result = transfer(actor.account, to.account, request.amount ?? 0);
        if (result.ok) pushFeed(this.feed, feedEntry("transfer", addr, actor.name, result.amount, now));
        return result;
      }
      case "grant": {
        const to = target();
        if (!to) return { ok: false, code: "unknown_member" };
        result = grant(to.account, request.amount ?? 0);
        if (result.ok) pushFeed(this.feed, feedEntry("grant", request.to, to.name, result.amount, now));
        return result;
      }
      case "reset": {
        const to = target();
        if (!to) return { ok: false, code: "unknown_member" };
        return reset(to.account);
      }
      case "price":
        return setPrice(this.config, request.item ?? "elma", request.n ?? -1);
      case "cooldown":
        return setCooldown(this.config, request.minutes ?? -1);
      case "admin": {
        // The admin right is the deployer's own setting.
        if (addr !== this.deployer) return { ok: false, code: "forbidden" };
        if (!request.to || request.to === this.deployer) return { ok: false, code: "invalid" };
        const without = this.admins.filter((admin) => admin !== request.to);
        if (request.on === false) {
          this.admins = without;
        } else if (!this.admins.includes(request.to)) {
          if (this.admins.length >= 16) return { ok: false, code: "full" };
          this.admins = [...without, request.to];
        }
        return { ok: true };
      }
      default:
        return { ok: false, code: "invalid" };
    }
  }

  /**
   * Applies every queued request at `now`, in arrival order, at most one per member and kind
   * (later ones of a pass are skipped and count as answered). Answers the new state to
   * publish, or null when nothing changed or this page is not the host.
   */
  process(now) {
    if (this.queue.length === 0 || !this.hosting()) return null;
    const batch = this.queue;
    this.queue = [];
    const taken = new Set();
    let changed = false;
    for (const { addr, device, sequence, request } of batch) {
      const held = this.accounts.get(addr);
      if (held && sequence <= (held.s[device] ?? 0)) continue;
      // A member's further device past the bound: its requests are not applied.
      if (held && !(device in held.s) && Object.keys(held.s).length >= LIMITS.MAX_DEVICES) continue;
      const once = `${addr}\u0000${request.kind}`;
      if (taken.has(once)) {
        if (held) {
          held.s[device] = Math.max(held.s[device] ?? 0, sequence);
          changed = true;
        }
        continue;
      }
      taken.add(once);
      const result = this.apply(addr, request, now);
      const row = this.accounts.get(addr);
      if (!row) continue; // the ledger is full: nothing to record against
      row.s[device] = Math.max(row.s[device] ?? 0, sequence);
      row.r = {
        k: request.kind,
        ok: result.ok === true,
        c: result.ok ? "" : String(result.code ?? "invalid"),
        w: result.wait_ms ?? 0,
        q: sequence,
        d: device,
      };
      changed = true;
    }
    return changed ? this.publish() : null;
  }

  /** The deployer's own action, applied at once (no request update needed); null when this
   * page is not the host. */
  act(request, now) {
    if (!this.hosting()) return { result: { ok: false, code: "not_host" }, state: null };
    const result = this.apply(this.deployer, request, now);
    return { result, state: this.publish() };
  }

  publish() {
    this.seq += 1;
    // This device's own claim to host counts at once, before its echo comes back.
    this.elected = electHost(this.elected, { seq: this.seq, hk: this.hostKey });
    return stateUpdate({
      authority: "page",
      hk: this.hostKey,
      config: this.config,
      rows: this.rows(),
      feed: this.feed,
      admins: this.admins,
      seq: this.seq,
    });
  }

  rows() {
    return [...this.accounts.entries()]
      .sort(([left], [right]) => (left < right ? -1 : left > right ? 1 : 0))
      .map(([addr, held]) => ({
        a: addr,
        n: held.name,
        b: held.account.balance,
        e: held.account.elma,
        c: held.account.last_claim_ms,
        s: held.s,
        r: held.r,
      }));
  }
}
