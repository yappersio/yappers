// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Spacecoin works like an API: one holder keeps the ledger, everyone else asks and gets answers.
// When a person (not a bot) deploys the card, one device of theirs is the holder (mode 0, no
// bot), and this file is its referee and the members' side of the exchange.
//
// - The ledger lives only in the holder device's own storage (and in the files the deployer
//   exports to move or back it up). No update ever carries it.
// - The holder announces itself (`host`: its key, a number and the ledger's public key). The
//   best announcement (highest number, then lowest key) is the holder; the deployer's other
//   devices only read and say "open it on the device that posted it". Importing a ledger file
//   announces a higher number: the importing device takes over.
// - Members send request updates: an id, the asking device's public key and the request body
//   (the action and its parameters) sealed to the ledger's public key (seal.js), padded to a
//   fixed size. Other members learn who asked, never what.
// - The holder applies requests with the shared rules (ledger.js) in the order its device stored
//   them, at its own clock, at most MAX_PER_PASS a pass and MAX_PER_SENDER of one sender
//   (round-robin across senders), and answers each with an entry sealed to the asking device:
//   that member's own balance, cooldown and result, nothing else. Answers ride `res` updates of
//   at most UPDATE_BUDGET bytes, many per update.
// - A request is applied once: the ledger keeps the ids it applied (per sender) and the outbox of
//   answers not yet sent, and the exported file keeps both. Importing a file re-reads the log and
//   applies, in order, every logged request the file has not applied: restoring an older file
//   replays the later requests instead of rolling them back. `last_serial` (every request at or
//   below it is done on this device) lets the holder forget requests it finished.
// - A holder that lost its storage cannot rebuild the balances from the answers (they are
//   sealed): restore an exported file.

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
import { isKeyPair, isPublicKey, newKeyPair, seal, unseal } from "./seal.js";

export const KINDS = Object.freeze([...MEMBER_KINDS, ...ADMIN_KINDS]);
export const LEDGER_KEY = "spacecoin.ledger";
/** The longest back-off after a failed publish. */
export const MAX_BACKOFF_MS = 60_000;

const encoder = new TextEncoder();
const bytes = (value) => encoder.encode(JSON.stringify(value)).length;
const SEALED = /^[A-Za-z0-9_-]{1,16000}$/;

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

/** A request update a page sends: its id, its device key and the sealed body. */
export function requestUpdate(id, pk, sealed) {
  return { v: VERSION, type: "req", id, pk, epk: sealed.epk, iv: sealed.iv, ct: sealed.ct };
}

/** A request update, bounded: `{id, pk, sealed}`; null when the payload is no request. */
export function readRequest(payload) {
  if (!payload || payload.v !== VERSION || payload.type !== "req") return null;
  if (typeof payload.id !== "string" || !/^[0-9a-f]{8,32}$/.test(payload.id)) return null;
  if (!isPublicKey(payload.pk) || !isPublicKey(payload.epk)) return null;
  if (typeof payload.iv !== "string" || !/^[A-Za-z0-9_-]{16}$/.test(payload.iv)) return null;
  if (typeof payload.ct !== "string" || !SEALED.test(payload.ct)) return null;
  return { id: payload.id, pk: payload.pk, sealed: { epk: payload.epk, iv: payload.iv, ct: payload.ct } };
}

/** The body a member seals: the action and its parameters. */
export function requestBody(kind, params, name) {
  return { kind, name: cleanName(name), ...params };
}

/** A request body the holder opened, bounded; null when it is none. */
export function readRequestBody(value) {
  if (!value || typeof value !== "object" || !KINDS.includes(value.kind)) return null;
  const body = { kind: value.kind, name: cleanName(value.name) };
  if (typeof value.item === "string" && ITEMS.includes(value.item)) body.item = value.item;
  if (isCount(value.n, 0, LIMITS.MAX_PRICE)) body.n = value.n;
  if (isCount(value.amount, 0, LIMITS.MAX_AMOUNT)) body.amount = value.amount;
  if (isCount(value.minutes, 0, LIMITS.MAX_COOLDOWN_MIN)) body.minutes = value.minutes;
  if (isCount(value.max_cost, 0, Number.MAX_SAFE_INTEGER)) body.max_cost = value.max_cost;
  if (isWalletCode(value.to)) body.to = value.to;
  if (typeof value.on === "boolean") body.on = value.on;
  return body;
}

/** The holder's announcement: its key, its number and the public key requests are sealed to. */
export function hostUpdate(hk, n, pk) {
  return { v: VERSION, type: "host", hk, n, pk };
}

export function readHost(payload) {
  if (!payload || payload.v !== VERSION || payload.type !== "host") return null;
  if (typeof payload.hk !== "string" || !/^[0-9a-f]{1,32}$/.test(payload.hk)) return null;
  if (!isCount(payload.n, 1, Number.MAX_SAFE_INTEGER)) return null;
  if (!isPublicKey(payload.pk)) return null;
  return { hk: payload.hk, n: payload.n, pk: payload.pk };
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

/** A fresh ledger for the holder key `hk`, announced as number `n`, with its own key pair. */
export async function newLedger(deployer, hk, n) {
  return {
    v: VERSION,
    deployer,
    hk,
    n,
    key: await newKeyPair(),
    config: newConfig(),
    accounts: {},
    admins: [],
    last_serial: 0,
    applied: {},
    outbox: [],
  };
}

function readApplied(value) {
  const applied = {};
  if (!value || typeof value !== "object") return applied;
  for (const [addr, ids] of Object.entries(value)) {
    if (!addr || addr.length > 128 || !Array.isArray(ids)) continue;
    applied[addr] = ids.filter((id) => typeof id === "string" && /^[0-9a-f]{8,32}$/.test(id));
  }
  return applied;
}

/** A ledger read from storage or an imported file, every field bounded; null when it is none. */
export function readLedger(text, deployer) {
  let value;
  try {
    value = typeof text === "string" ? JSON.parse(text) : text;
  } catch {
    return null;
  }
  if (!value || value.v !== VERSION || value.deployer !== deployer || !isKeyPair(value.key)) return null;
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
    key: { pk: value.key.pk, jwk: value.key.jwk },
    config: readConfig(value.config),
    accounts,
    admins: (Array.isArray(value.admins) ? value.admins : []).filter((addr) => typeof addr === "string").slice(0, 16),
    last_serial: isCount(value.last_serial, 0, Number.MAX_SAFE_INTEGER) ? value.last_serial : 0,
    applied: readApplied(value.applied),
    outbox: Array.isArray(value.outbox)
      ? value.outbox.filter((entry) => entry && typeof entry.id === "string" && typeof entry.to === "string")
      : [],
  };
}

/** Up to `total` requests, at most `perSender` of one sender, round-robin across senders. */
export function roundRobin(requests, total, perSender) {
  const bySender = new Map();
  for (const request of requests) {
    if (!bySender.has(request.addr)) bySender.set(request.addr, []);
    bySender.get(request.addr).push(request);
  }
  const picked = [];
  for (let round = 0; round < perSender && picked.length < total; round += 1) {
    for (const queue of bySender.values()) {
      if (picked.length >= total) break;
      if (queue[round]) picked.push(queue[round]);
    }
  }
  return picked.sort((a, b) => a.serial - b.serial);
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
    this.answered = new Set(); // `addr:id` of the answers in the log
    this.requests = []; // {addr, serial, request}, in stored order, not yet done
    this.replayed = false;
    this.queue = Promise.resolve(); // one start, pass or import at a time
    this.failures = 0; // publishes failed in a row
    this.retryAt = 0; // no pass before this time after a failed publish
  }

  /** Runs `work` after every earlier start, pass and import. */
  serial(work) {
    const run = this.queue.then(work);
    this.queue = run.catch(() => {});
    return run;
  }

  applied(addr, id) {
    return Boolean(this.ledger?.applied[addr]?.includes(id));
  }

  /** Whether a request is done on this device: at or below `last_serial`, or applied. */
  done(addr, serial, id) {
    return Boolean(this.ledger) && (serial <= this.ledger.last_serial || this.applied(addr, id));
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
        for (const entry of answers) this.answered.add(`${entry.to}:${entry.id}`);
        return;
      }
    }
    const request = readRequest(update?.payload);
    if (!request || this.done(addr, serial, request.id)) return;
    this.requests.push({ addr, serial, request });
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
    return this.serial(async () => {
      if (this.role() !== "fresh") return false;
      this.ledger = await newLedger(this.deployer, this.hostKey, 1);
      this.save();
      return true;
    });
  }

  save() {
    this.storage.setItem(LEDGER_KEY, JSON.stringify(this.ledger));
  }

  /**
   * The ledger as a file the deployer keeps, to move or restore the card's holder: balances,
   * the ids it applied, the answers not yet sent and its private key (keep the file private).
   */
  exportLedger() {
    return JSON.stringify(this.ledger);
  }

  /**
   * Takes over with an exported file: this device becomes the holder. The log must be read
   * again (`receive` every stored update, then `ready`; a page reloads): every logged request
   * the file has not applied is applied then, in order.
   */
  importLedger(text) {
    return this.serial(async () => {
      const ledger = readLedger(text, this.deployer);
      if (!ledger) return false;
      ledger.hk = this.hostKey;
      ledger.n = Math.max(ledger.n, this.best?.n ?? 0) + 1;
      // This device's serials are not the exporter's: the applied ids decide.
      ledger.last_serial = 0;
      this.ledger = ledger;
      this.save();
      this.requests = [];
      this.answered = new Set();
      this.best = null;
      this.replayed = false;
      return true;
    });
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
    if (!this.ledger) return this.requests.filter(({ addr, request }) => !this.answered.has(`${addr}:${request.id}`)).length;
    return this.requests.filter(({ addr, serial, request }) => !this.done(addr, serial, request.id)).length;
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
    const named = (to, result) => ({ ...result, to_name: accounts[to].name, to_code: walletCode(to) });
    switch (kind) {
      case "balance":
        return { ok: true };
      case "claim":
        return claim(actor, config, now);
      case "buy":
        return buy(actor, config, request.item ?? "elma", request.n ?? 1, request.max_cost);
      case "transfer": {
        const to = target();
        if (!to) return { ok: false, code: "unknown_member" };
        return named(to, transfer(actor, accounts[to], request.amount ?? 0));
      }
      case "grant": {
        const to = target();
        if (!to) return { ok: false, code: "unknown_member" };
        return named(to, grant(accounts[to], request.amount ?? 0));
      }
      case "reset": {
        const to = target();
        if (!to) return { ok: false, code: "unknown_member" };
        return named(to, reset(accounts[to]));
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
        return named(to, { ok: true });
      }
      default:
        return { ok: false, code: "invalid" };
    }
  }

  /** Applies one stored request and puts its sealed answer in the outbox. */
  async answer({ addr, request }, now) {
    // The seal is bound to the host-verified sender and its answer key.
    const body = readRequestBody(
      await unseal(this.ledger.key.jwk, request.sealed, `${addr}:${request.pk}`)
    );
    const result = body ? this.apply(addr, body, now) : { ok: false, code: "invalid" };
    const account = this.ledger.accounts[addr] ?? newAccount();
    const answer = {
      id: request.id,
      kind: body?.kind ?? "",
      ok: result.ok === true,
      code: result.ok ? "" : String(result.code ?? "invalid"),
      wait_ms: result.wait_ms ?? claimWait(account, this.ledger.config, now),
      balance: account.balance,
      elma: account.elma,
      config: this.ledger.config,
    };
    for (const field of ["amount", "need", "cost", "to_name", "to_code"]) {
      if (result[field] !== undefined) answer[field] = result[field];
    }
    this.ledger.outbox.push({ id: request.id, to: addr, ...(await seal(request.pk, answer)) });
    (this.ledger.applied[addr] ??= []).push(request.id);
  }

  /**
   * One pass at `now`: the updates to publish (an announcement when this device's is not the
   * best yet, then the sealed answers of up to MAX_PER_PASS requests). Nothing while replaying
   * or on a device that does not hold the ledger. Call `sent()` once they went out; while the
   * outbox waits, no new request is applied.
   */
  process(now) {
    return this.serial(() => this.processNow(now));
  }

  async processNow(now) {
    if (this.role() !== "host") return [];
    const updates = [];
    const ledger = this.ledger;
    if (!this.best || this.best.hk !== ledger.hk || this.best.n !== ledger.n || this.best.pk !== ledger.key.pk) {
      updates.push(hostUpdate(ledger.hk, ledger.n, ledger.key.pk));
    }
    if (ledger.outbox.length === 0) {
      const open = this.requests.filter(({ addr, serial, request }) => !this.done(addr, serial, request.id));
      const batch = roundRobin(open, LIMITS.MAX_PER_PASS, LIMITS.MAX_PER_SENDER);
      for (const one of batch) await this.answer(one, now);
      const left = open.filter(({ addr, request }) => !this.applied(addr, request.id));
      const highest = open.reduce((most, { serial }) => Math.max(most, serial), ledger.last_serial);
      ledger.last_serial = left.length ? Math.max(ledger.last_serial, left[0].serial - 1) : highest;
      // Finished requests leave memory; the applied ids keep them from coming back.
      this.requests = left;
      // Applied and answered as one: a crash before `sent()` sends the same answers again.
      this.save();
    }
    updates.push(...answerUpdates(ledger.hk, ledger.outbox));
    return updates.filter((update) => update.type !== "res" || update.answers.length > 0);
  }

  /** The last pass's updates went out. */
  sent() {
    if (!this.ledger || this.ledger.outbox.length === 0) return;
    this.ledger.outbox = [];
    this.save();
  }

  /**
   * One whole pass at `now`, after every earlier one: process, `publish(update)` each update
   * (false or a throw is a failure), then `sent()`. After a failure the outbox stays and the
   * next pass waits a back-off (1 s, doubling, at most MAX_BACKOFF_MS). Answers
   * `{sent, retry_ms}`: retry after `retry_ms` when it is not 0.
   */
  pass(now, publish) {
    return this.serial(async () => {
      if (now < this.retryAt) return { sent: false, retry_ms: this.retryAt - now };
      const updates = await this.processNow(now);
      for (const update of updates) {
        let ok;
        try {
          ok = (await publish(update)) !== false;
        } catch {
          ok = false;
        }
        if (!ok) {
          this.failures += 1;
          const wait = Math.min(MAX_BACKOFF_MS, 1000 * 2 ** Math.min(this.failures - 1, 16));
          this.retryAt = now + wait;
          return { sent: false, retry_ms: wait };
        }
      }
      this.failures = 0;
      this.retryAt = 0;
      this.sent();
      return { sent: true, retry_ms: 0 };
    });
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
    this.best = null; // the holder's best announcement: its public key seals requests
    this.sentIds = new Map(); // id -> kind ("" when only the log showed it), of this member's requests
    this.answers = new Map(); // id -> answer
    let last = null;
    try {
      last = JSON.parse(storage.getItem("spacecoin.answer") ?? "null");
    } catch {
      last = null;
    }
    this.last = last;
  }

  /** Whether a holder announced itself: requests can be sealed to it. */
  hostKnown() {
    return Boolean(this.best);
  }

  /** A request update sealed to the holder; null while no holder announced itself. */
  async request(kind, params, name) {
    if (!this.best) return null;
    const id = newRequestId();
    const sealed = await seal(
      this.best.pk,
      requestBody(kind, params, name),
      `${this.selfAddr}:${this.keyPair.pk}`
    );
    this.sentIds.set(id, kind);
    return requestUpdate(id, this.keyPair.pk, sealed);
  }

  /** One update; resolves with the answers it brought this member. */
  async receive(update) {
    const { addr } = senderOf(update);
    const request = readRequest(update?.payload);
    if (addr === this.selfAddr && request && request.pk === this.keyPair.pk) {
      if (!this.sentIds.has(request.id)) this.sentIds.set(request.id, "");
      return [];
    }
    if (addr !== this.deployer) return [];
    const announced = readHost(update?.payload);
    if (announced) {
      if (beats(announced, this.best)) this.best = announced;
      return [];
    }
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
