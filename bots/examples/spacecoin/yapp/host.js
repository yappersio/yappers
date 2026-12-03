// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Spacecoin works like an API: one holder keeps the ledger, everyone else asks and gets answers.
// When a person (not a bot) deploys the card, one device of theirs is the holder (mode 0, no
// bot), and this file is its referee and the members' side of the exchange.
//
// - The ledger lives only in the holder device's own storage (and in the files the deployer
//   exports to move or back it up). No update ever carries it.
// - Members send request updates (`req`: an id, the action, the device's public key). The
//   holder applies them with the shared rules (ledger.js) in the order its device stored them,
//   at its own clock, at most MAX_PER_PASS a pass, and answers each with an entry sealed to the
//   asking device (seal.js): that member's own balance, cooldown and result, nothing else.
//   Answers ride `res` updates of at most UPDATE_BUDGET bytes, many per update.
// - A request is applied once: the ledger keeps the last storage serial the holder processed
//   (saved with the ledger, before the answers go out, which wait in an outbox until sent), and
//   a request whose id already has an answer in the log is never applied again (after an
//   import on another device too).
// - The holder announces itself (`host`: its key and a number). The best announcement (highest
//   number, then lowest key) is the holder; the deployer's other devices only read and say
//   "open it on the device that posted it". Importing a ledger file announces a higher number:
//   the importing device takes over. A holder that lost its storage cannot rebuild the
//   balances from the answers (they are sealed): restore an exported file.

import {
  ADMIN_KINDS,
  ITEMS,
  LIMITS,
  MEMBER_KINDS,
  VERSION,
  buy,
  claim,
  claimWait,
  cleanName,
  grant,
  isCount,
  isWalletCode,
  newAccount,
  newConfig,
  readAccount,
  readConfig,
  reset,
  setCooldown,
  setPrice,
  transfer,
  walletCode,
} from "./ledger.js";
import { isPublicKey, seal, unseal } from "./seal.js";

export const KINDS = Object.freeze([...MEMBER_KINDS, ...ADMIN_KINDS]);
export const LEDGER_KEY = "spacecoin.ledger";

const encoder = new TextEncoder();
const bytes = (value) => encoder.encode(JSON.stringify(value)).length;

function randomHex(count) {
  const held = new Uint8Array(count);
  globalThis.crypto.getRandomValues(held);
  return [...held].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** A request id or host key: random hex. */
export const newRequestId = () => randomHex(12);
export const newHostKey = () => randomHex(12);

/** The host-verified author of an update and this device's storage serial for it. */
export function senderOf(update) {
  const addr = update?.yappers?.sender?.addr;
  return {
    addr: typeof addr === "string" ? addr : "",
    serial: isCount(update?.serial, 0, Number.MAX_SAFE_INTEGER) ? update.serial : 0,
  };
}

/** A request update a page sends. */
export function requestUpdate(kind, params, { id, pk, name }) {
  return { v: VERSION, type: "req", id, kind, pk, name: cleanName(name), ...params };
}

/** A request, bounded; null when the payload is no request. */
export function readRequest(payload) {
  if (!payload || payload.v !== VERSION || payload.type !== "req") return null;
  if (!KINDS.includes(payload.kind)) return null;
  if (typeof payload.id !== "string" || !/^[0-9a-f]{8,32}$/.test(payload.id)) return null;
  if (!isPublicKey(payload.pk)) return null;
  const request = { id: payload.id, kind: payload.kind, pk: payload.pk, name: cleanName(payload.name) };
  if (typeof payload.item === "string" && ITEMS.includes(payload.item)) request.item = payload.item;
  if (isCount(payload.n, 0, LIMITS.MAX_PRICE)) request.n = payload.n;
  if (isCount(payload.amount, 0, LIMITS.MAX_AMOUNT)) request.amount = payload.amount;
  if (isCount(payload.minutes, 0, LIMITS.MAX_COOLDOWN_MIN)) request.minutes = payload.minutes;
  if (isWalletCode(payload.to)) request.to = payload.to;
  if (typeof payload.on === "boolean") request.on = payload.on;
  return request;
}

/** The holder's announcement. */
export function hostUpdate(hk, n) {
  return { v: VERSION, type: "host", hk, n };
}

export function readHost(payload) {
  if (!payload || payload.v !== VERSION || payload.type !== "host") return null;
  if (typeof payload.hk !== "string" || !/^[0-9a-f]{1,32}$/.test(payload.hk)) return null;
  if (!isCount(payload.n, 1, Number.MAX_SAFE_INTEGER)) return null;
  return { hk: payload.hk, n: payload.n };
}

/** Whether announcement `candidate` beats `held`: the higher number, then the lower key. */
export function beats(candidate, held) {
  if (!candidate) return false;
  if (!held) return true;
  return candidate.n > held.n || (candidate.n === held.n && candidate.hk < held.hk);
}

/** Sealed answers as `res` updates, as many entries per update as fit the budget. */
export function answerUpdates(hk, entries) {
  const updates = [];
  let current = null;
  for (const entry of entries) {
    if (!current) current = { v: VERSION, type: "res", hk, answers: [] };
    current.answers.push(entry);
    if (current.answers.length > 1 && bytes(current) > LIMITS.UPDATE_BUDGET) {
      current.answers.pop();
      updates.push(current);
      current = { v: VERSION, type: "res", hk, answers: [entry] };
    }
  }
  if (current) updates.push(current);
  return updates;
}

/** The answers of a `res` update: `{id, to, epk, iv, ct}` each; null when it is none. */
export function readAnswers(payload) {
  if (!payload || payload.v !== VERSION || payload.type !== "res" || !Array.isArray(payload.answers)) return null;
  return payload.answers.filter(
    (entry) =>
      entry &&
      typeof entry.id === "string" &&
      typeof entry.to === "string" &&
      typeof entry.epk === "string" &&
      typeof entry.iv === "string" &&
      typeof entry.ct === "string"
  );
}

/** A fresh ledger for the holder key `hk`, announced as number `n`. */
export function newLedger(deployer, hk, n) {
  return { v: VERSION, deployer, hk, n, config: newConfig(), accounts: {}, admins: [], last_serial: 0, outbox: [] };
}

/** A ledger read from storage or an imported file, every field bounded; null when it is none. */
export function readLedger(text, deployer) {
  let value;
  try {
    value = typeof text === "string" ? JSON.parse(text) : text;
  } catch {
    return null;
  }
  if (!value || value.v !== VERSION || value.deployer !== deployer) return null;
  const accounts = {};
  for (const [addr, held] of Object.entries(value.accounts ?? {})) {
    if (typeof addr !== "string" || !addr || addr.length > 128) continue;
    accounts[addr] = { ...readAccount(held), name: cleanName(held?.name) };
  }
  return {
    v: VERSION,
    deployer,
    hk: typeof value.hk === "string" && /^[0-9a-f]{1,32}$/.test(value.hk) ? value.hk : newHostKey(),
    n: isCount(value.n, 1, Number.MAX_SAFE_INTEGER) ? value.n : 1,
    config: readConfig(value.config),
    accounts,
    admins: (Array.isArray(value.admins) ? value.admins : []).filter((addr) => typeof addr === "string").slice(0, 16),
    last_serial: isCount(value.last_serial, 0, Number.MAX_SAFE_INTEGER) ? value.last_serial : 0,
    outbox: Array.isArray(value.outbox) ? value.outbox.filter((entry) => entry && typeof entry.id === "string") : [],
  };
}

/**
 * The holder's side. `storage` is the device's own storage (`getItem`/`setItem`, like
 * `localStorage`); `hostKey` the key this device would announce with.
 */
export class PageHost {
  constructor({ deployer, storage, hostKey = newHostKey() }) {
    this.deployer = deployer;
    this.storage = storage;
    this.hostKey = hostKey;
    this.ledger = readLedger(storage.getItem(LEDGER_KEY), deployer);
    this.best = null; // the best announcement seen
    this.answered = new Set(); // request ids with an answer in the log
    this.requests = []; // {addr, serial, request}, in stored order
    this.replayed = false;
  }

  /** Every update, in the order this device stored it. */
  receive(update) {
    const { addr, serial } = senderOf(update);
    if (!addr) return;
    if (addr === this.deployer) {
      const announced = readHost(update?.payload);
      if (announced) {
        if (beats(announced, this.best)) this.best = announced;
        return;
      }
      const answers = readAnswers(update?.payload);
      if (answers) {
        for (const entry of answers) this.answered.add(entry.id);
        return;
      }
    }
    const request = readRequest(update?.payload);
    if (request) this.requests.push({ addr, serial, request });
  }

  /** The stored updates have replayed. */
  ready() {
    this.replayed = true;
  }

  /**
   * What this device is: `replaying` (not yet), `host` (it holds the ledger and its
   * announcement is the best or is coming), `reader` (another device holds it), or `fresh`
   * (no ledger anywhere yet: this device may start one).
   */
  role() {
    if (!this.replayed) return "replaying";
    if (this.ledger) {
      const own = { hk: this.ledger.hk, n: this.ledger.n };
      if (!this.best || this.best.hk === own.hk || beats(own, this.best)) return "host";
      return "reader";
    }
    return this.best ? "reader" : "fresh";
  }

  /** Starts a ledger on a card nobody holds yet. */
  start() {
    if (this.role() !== "fresh") return false;
    this.ledger = newLedger(this.deployer, this.hostKey, 1);
    this.save();
    return true;
  }

  save() {
    this.storage.setItem(LEDGER_KEY, JSON.stringify(this.ledger));
  }

  /** The ledger as a file the deployer keeps, to move or restore the card's holder. */
  exportLedger() {
    const { outbox: _outbox, ...kept } = this.ledger;
    return JSON.stringify(kept);
  }

  /** Takes over with an exported file: this device becomes the holder. */
  importLedger(text) {
    const ledger = readLedger(text, this.deployer);
    if (!ledger) return false;
    ledger.hk = this.hostKey;
    ledger.n = Math.max(ledger.n, this.best?.n ?? 0) + 1;
    // This device's serials are not the exporter's: answered ids keep requests from repeating.
    ledger.last_serial = 0;
    ledger.outbox = [];
    this.ledger = ledger;
    this.save();
    return true;
  }

  isAdmin(addr) {
    return addr === this.deployer || this.ledger.admins.includes(addr);
  }

  /** The account a wallet code names, when exactly one does. */
  byCode(code) {
    const found = Object.keys(this.ledger.accounts).filter((addr) => walletCode(addr) === code);
    return found.length === 1 ? found[0] : null;
  }

  /** Requests the holder has yet to answer. */
  pending() {
    if (!this.ledger) return this.requests.filter(({ request }) => !this.answered.has(request.id)).length;
    return this.requests.filter(
      ({ serial, request }) => serial > this.ledger.last_serial && !this.answered.has(request.id)
    ).length;
  }

  /** One action of `addr`, the shared rules at `now`, answered with what concerns `addr`. */
  apply(addr, request, now) {
    const kind = request.kind;
    const accounts = this.ledger.accounts;
    const config = this.ledger.config;
    if (ADMIN_KINDS.includes(kind) && !this.isAdmin(addr)) return { ok: false, code: "forbidden" };
    const actor = (accounts[addr] ??= { ...newAccount(), name: "" });
    if (request.name) actor.name = request.name;
    const target = () => (request.to ? this.byCode(request.to) : null);
    switch (kind) {
      case "balance":
        return { ok: true };
      case "claim":
        return claim(actor, config, now);
      case "buy":
        return buy(actor, config, request.item ?? "elma", request.n ?? 1);
      case "transfer": {
        const to = target();
        if (!to) return { ok: false, code: "unknown_member" };
        const result = transfer(actor, accounts[to], request.amount ?? 0);
        return { ...result, to_name: accounts[to].name };
      }
      case "grant": {
        const to = target();
        if (!to) return { ok: false, code: "unknown_member" };
        return { ...grant(accounts[to], request.amount ?? 0), to_name: accounts[to].name };
      }
      case "reset": {
        const to = target();
        if (!to) return { ok: false, code: "unknown_member" };
        return { ...reset(accounts[to]), to_name: accounts[to].name };
      }
      case "price":
        return setPrice(config, request.item ?? "elma", request.n ?? -1);
      case "cooldown":
        return setCooldown(config, request.minutes ?? -1);
      case "admin": {
        // The admin right is the deployer's own setting.
        if (addr !== this.deployer) return { ok: false, code: "forbidden" };
        const to = target();
        if (!to || to === this.deployer) return { ok: false, code: "unknown_member" };
        const without = this.ledger.admins.filter((admin) => admin !== to);
        if (request.on === false) this.ledger.admins = without;
        else if (!this.ledger.admins.includes(to)) {
          if (this.ledger.admins.length >= 16) return { ok: false, code: "full" };
          this.ledger.admins = [...without, to];
        }
        return { ok: true, to_name: accounts[to].name };
      }
      default:
        return { ok: false, code: "invalid" };
    }
  }

  /**
   * One pass at `now`: the updates to publish (an announcement when this device's is not the
   * best yet, then the sealed answers of up to MAX_PER_PASS requests). Nothing while replaying
   * or on a device that does not hold the ledger. Call `sent()` once they went out.
   */
  async process(now) {
    if (this.role() !== "host") return [];
    const updates = [];
    if (!this.best || this.best.hk !== this.ledger.hk || this.best.n !== this.ledger.n) {
      updates.push(hostUpdate(this.ledger.hk, this.ledger.n));
    }
    if (this.ledger.outbox.length === 0) {
      const batch = this.requests
        .filter(({ serial, request }) => serial > this.ledger.last_serial && !this.answered.has(request.id))
        .slice(0, LIMITS.MAX_PER_PASS);
      for (const { addr, serial, request } of batch) {
        const result = this.apply(addr, request, now);
        const account = this.ledger.accounts[addr];
        const answer = {
          id: request.id,
          kind: request.kind,
          ok: result.ok === true,
          code: result.ok ? "" : String(result.code ?? "invalid"),
          wait_ms: result.wait_ms ?? claimWait(account, this.ledger.config, now),
          balance: account.balance,
          elma: account.elma,
          config: this.ledger.config,
        };
        for (const field of ["amount", "need", "to_name"]) if (result[field] !== undefined) answer[field] = result[field];
        this.ledger.outbox.push({ id: request.id, to: addr, ...(await seal(request.pk, answer)) });
        this.answered.add(request.id);
        this.ledger.last_serial = Math.max(this.ledger.last_serial, serial);
      }
      // Applied and answered as one: a crash before `sent()` sends the same answers again.
      this.save();
    }
    updates.push(...answerUpdates(this.ledger.hk, this.ledger.outbox));
    return updates.filter((update) => update.type !== "res" || update.answers.length > 0);
  }

  /** The last pass's updates went out. */
  sent() {
    if (!this.ledger || this.ledger.outbox.length === 0) return;
    this.ledger.outbox = [];
    this.save();
  }
}

/**
 * A member's side: its device key, its requests and the answers sealed to it. `storage` keeps
 * the key and the last answer, so a reload shows the member's own state at once.
 */
export class MemberSide {
  constructor({ selfAddr, deployer, storage, keyPair }) {
    this.selfAddr = selfAddr;
    this.deployer = deployer;
    this.storage = storage;
    this.keyPair = keyPair;
    this.sentIds = new Map(); // id -> kind, of this member's requests
    this.answers = new Map(); // id -> answer
    let last = null;
    try {
      last = JSON.parse(storage.getItem("spacecoin.answer") ?? "null");
    } catch {
      last = null;
    }
    this.last = last;
  }

  request(kind, params, name) {
    const id = newRequestId();
    this.sentIds.set(id, kind);
    return requestUpdate(kind, params, { id, pk: this.keyPair.pk, name });
  }

  /** One update; resolves with the answers it brought this member. */
  async receive(update) {
    const { addr } = senderOf(update);
    const request = readRequest(update?.payload);
    if (addr === this.selfAddr && request && request.pk === this.keyPair.pk) {
      this.sentIds.set(request.id, request.kind);
      return [];
    }
    if (addr !== this.deployer) return [];
    const entries = readAnswers(update?.payload) ?? [];
    const opened = [];
    for (const entry of entries) {
      if (entry.to !== this.selfAddr || !this.sentIds.has(entry.id) || this.answers.has(entry.id)) continue;
      const answer = await unseal(this.keyPair.jwk, entry);
      if (!answer || answer.id !== entry.id) continue;
      this.answers.set(entry.id, answer);
      this.last = answer;
      this.storage.setItem("spacecoin.answer", JSON.stringify(answer));
      opened.push(answer);
    }
    return opened;
  }

  /** Kinds of this member's requests still waiting for the holder. */
  waiting() {
    return [...this.sentIds].filter(([id]) => !this.answers.has(id)).map(([, kind]) => kind);
  }
}
