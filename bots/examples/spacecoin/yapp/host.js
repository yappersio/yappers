// MIT License. Copyright (c) 2026 Yappers contributors.
//
// The in-page host referee: when a person (not a bot) deploys Spacecoin, their own page is the
// authority (mode 0, no bot). Members send request updates; the deployer's page applies them
// with the shared rules (ledger.js) in the order its device stored them, and publishes the whole
// ledger as one `state` update. Every page renders only the deployer's published state.
//
// - Replays are safe: each member's row keeps the sequence of the last request applied (`s`,
//   the host-verified per-author sequence), so reopening the Yapp never applies a request twice.
// - One request per member and kind per pass: extra ones are skipped, so members cannot flood
//   the host. Pages also send one at a time per kind.
// - Time is the host's own clock when it applies a request: a claim queued while the host was
//   away is judged when the host opens the Yapp again.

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

/** The host-verified author of an update and its per-author sequence. */
export function senderOf(update) {
  const addr = update?.yappers?.sender?.addr;
  const sequence = update?.yappers?.sequence;
  return {
    addr: typeof addr === "string" ? addr : "",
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

export class PageHost {
  /** `deployer` is the host-verified deployer address (`webxdc.yappers.deployer`). */
  constructor(deployer) {
    this.deployer = deployer;
    this.config = newConfig();
    this.accounts = new Map(); // addr -> {account, name, s, r}
    this.admins = [];
    this.feed = [];
    this.seq = 0;
    this.queue = [];
  }

  isAdmin(addr) {
    return addr === this.deployer || this.admins.includes(addr);
  }

  /** Every update, in the order this device stored it. */
  receive(update) {
    const { addr, sequence } = senderOf(update);
    if (!addr) return;
    if (addr === this.deployer) {
      const state = readState(update?.payload);
      // Only a newer own state restores: an echo of an older one never undoes later work.
      if (state && state.authority === "page" && state.seq > this.seq) this.restore(state);
      return;
    }
    const request = readRequest(update?.payload);
    if (!request) return;
    const held = this.accounts.get(addr);
    if (held && sequence <= held.s) return;
    this.queue.push({ addr, sequence, request });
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
        s: row.s,
        r: row.r,
      });
    }
    // Requests a restored state already answered leave the queue.
    this.queue = this.queue.filter(({ addr, sequence }) => {
      const held = this.accounts.get(addr);
      return !held || sequence > held.s;
    });
  }

  /** Requests waiting for the next pass. */
  pending() {
    return this.queue.length;
  }

  holder(addr, name) {
    let held = this.accounts.get(addr);
    if (!held) {
      if (this.accounts.size >= LIMITS.MAX_PAGE_ACCOUNTS) return null;
      held = { account: newAccount(), name: "", s: 0, r: null };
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
   * publish, or null when nothing changed.
   */
  process(now) {
    if (this.queue.length === 0) return null;
    const batch = this.queue;
    this.queue = [];
    const taken = new Set();
    let changed = false;
    for (const { addr, sequence, request } of batch) {
      const held = this.accounts.get(addr);
      if (held && sequence <= held.s) continue;
      const once = `${addr}\u0000${request.kind}`;
      if (taken.has(once)) {
        if (held) held.s = Math.max(held.s, sequence);
        changed = true;
        continue;
      }
      taken.add(once);
      const result = this.apply(addr, request, now);
      const row = this.accounts.get(addr);
      if (!row) continue; // the ledger is full: nothing to record against
      row.s = Math.max(row.s, sequence);
      row.r = {
        k: request.kind,
        ok: result.ok === true,
        c: result.ok ? "" : String(result.code ?? "invalid"),
        w: result.wait_ms ?? 0,
        q: sequence,
      };
      changed = true;
    }
    return changed ? this.publish() : null;
  }

  /** The deployer's own action, applied at once (no request update needed). */
  act(request, now) {
    const result = this.apply(this.deployer, request, now);
    return { result, state: this.publish() };
  }

  publish() {
    this.seq += 1;
    return stateUpdate({
      authority: "page",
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
