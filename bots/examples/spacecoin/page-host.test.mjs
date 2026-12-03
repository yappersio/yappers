// The in-page host referee (yapp/host.js) and the shared rules (yapp/ledger.js), without a DOM:
// a person deploys Spacecoin, members send request updates, the deployer's hosting page applies
// them.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { buildXdc } from "./build-yapp.mjs";
import { PageHost, StateFold, largestStateBytes, requestUpdate } from "./yapp/host.js";
import { LIMITS, readState } from "./yapp/ledger.js";
import { MODE, modeFrom, modeFromProbe } from "./yapp/mode.js";

const here = dirname(fileURLToPath(import.meta.url));
const HOST = "h".repeat(64);
const HOST_KEY = "0a0a0a0a0a0a0a0a0a0a0a0a";
const ADA = "a".repeat(64);
const EMRE = "e".repeat(64);
const T0 = 1_800_000_000_000;
const MIN = 60_000;

/** A device log: each device's updates carry that device's own growing sequence. */
class Log {
  constructor() {
    this.updates = [];
    this.sequences = new Map();
  }
  push(addr, payload, device = `${addr.slice(0, 2)}-phone`) {
    const key = `${addr}/${device}`;
    const sequence = (this.sequences.get(key) ?? 0) + 1;
    this.sequences.set(key, sequence);
    const stored = { payload, yappers: { sender: { addr, device }, sequence } };
    this.updates.push(stored);
    return stored;
  }
  request(addr, kind, params = {}, { name = addr === ADA ? "Ada" : "Emre", device } = {}) {
    return this.push(addr, requestUpdate(kind, params, name), device);
  }
}

/** The host's pass: every new update received, then the queue applied and published. */
function pass(host, log, from, now) {
  for (const stored of log.updates.slice(from)) host.receive(stored);
  const state = host.process(now);
  if (state) log.push(HOST, state, "host-laptop");
  return state;
}

function row(state, addr) {
  return readState(state)?.rows.find((entry) => entry.a === addr) ?? null;
}

test("a cooldown refusal is the host's answer in the member's row", () => {
  const log = new Log();
  const host = new PageHost(HOST, HOST_KEY);
  log.request(ADA, "claim");
  let state = pass(host, log, 0, T0);
  assert.equal(row(state, ADA).b, 10);
  assert.deepEqual(row(state, ADA).r, { k: "claim", ok: true, c: "", w: 0, q: 1, d: "aa-phone" });
  let seen = log.updates.length;
  log.request(ADA, "claim");
  state = pass(host, log, seen, T0 + MIN);
  assert.equal(row(state, ADA).b, 10, "no second grant inside the cooldown");
  assert.deepEqual(row(state, ADA).r, { k: "claim", ok: false, c: "cooldown", w: 4 * MIN, q: 2, d: "aa-phone" });
  seen = log.updates.length;
  log.request(ADA, "claim");
  state = pass(host, log, seen, T0 + 5 * MIN);
  assert.equal(row(state, ADA).b, 20, "the cooldown is over at five minutes, host time");
});

test("a member's two devices never shadow each other's requests", () => {
  const log = new Log();
  const host = new PageHost(HOST, HOST_KEY);
  // Both devices' first update has sequence 1: per-device watermarks apply both.
  log.request(ADA, "claim", {}, { device: "aa-phone" });
  pass(host, log, 0, T0);
  let seen = log.updates.length;
  log.request(ADA, "buy", { item: "elma", n: 1 }, { device: "aa-laptop" });
  host.act({ kind: "price", n: 10 }, T0);
  const state = pass(host, log, seen, T0 + 1);
  assert.deepEqual([row(state, ADA).b, row(state, ADA).e], [0, 1]);
  assert.deepEqual(row(state, ADA).s, { "aa-phone": 1, "aa-laptop": 1 });
  // A replay applies nothing again.
  const reopened = new PageHost(HOST, HOST_KEY);
  for (const stored of log.updates) reopened.receive(stored);
  assert.equal(reopened.pending(), 0);
  // A fifth device of the same member is not tracked, so it is not applied.
  seen = log.updates.length;
  for (const device of ["d3", "d4", "d5"]) log.request(ADA, "claim", {}, { device });
  pass(host, log, seen, T0 + 10 * MIN);
  assert.equal(Object.keys(host.accounts.get(ADA).s).length, LIMITS.MAX_DEVICES);
});

test("concurrent requests never double-spend", () => {
  const log = new Log();
  const host = new PageHost(HOST, HOST_KEY);
  log.request(ADA, "claim");
  log.request(EMRE, "claim");
  pass(host, log, 0, T0);
  // Ada holds 10 and spends them three ways at once: one transfer, then a second one in the
  // same pass (skipped: one request per member and kind), and a purchase that needs 10.
  host.act({ kind: "price", n: 10 }, T0);
  const seen = log.updates.length;
  log.request(ADA, "transfer", { to: EMRE, amount: 10 });
  log.request(ADA, "transfer", { to: EMRE, amount: 10 });
  log.request(ADA, "buy", { item: "elma", n: 1 });
  const state = pass(host, log, seen, T0 + 1000);
  assert.equal(row(state, ADA).b, 0);
  assert.equal(row(state, ADA).e, 0, "the purchase found no coins left");
  assert.equal(row(state, EMRE).b, 20);
  assert.equal(row(state, ADA).r.k, "buy");
  assert.equal(row(state, ADA).r.c, "insufficient");
  const total = readState(state).rows.reduce((sum, entry) => sum + entry.b, 0);
  assert.equal(total, 20, "coins are only moved, never made");
});

test("an offline host applies the queue when it opens, and a reopen never applies twice", () => {
  const log = new Log();
  // The host is away: members' requests only wait in the log.
  log.request(ADA, "claim");
  log.request(EMRE, "claim");
  log.request(EMRE, "transfer", { to: ADA, amount: 4 });
  const host = new PageHost(HOST, HOST_KEY);
  for (const stored of log.updates) host.receive(stored);
  assert.equal(host.pending(), 3, "three requests wait for the host");
  // Emre's transfer names Ada, who has a row only once her claim is applied: arrival order.
  const state = host.process(T0 + 60 * MIN);
  log.push(HOST, state, "host-laptop");
  assert.equal(row(state, ADA).b, 14);
  assert.equal(row(state, EMRE).b, 6);
  assert.equal(row(state, ADA).c, T0 + 60 * MIN, "judged at the host's own time");

  // The host opens the Yapp again: the whole log replays into a fresh page.
  const reopened = new PageHost(HOST, HOST_KEY);
  for (const stored of log.updates) reopened.receive(stored);
  assert.equal(reopened.pending(), 0, "every request is already answered");
  assert.equal(reopened.process(T0 + 61 * MIN), null);
  assert.deepEqual(reopened.rows(), host.rows());
});

test("only one device hosts: the deployer's other devices read", () => {
  const log = new Log();
  log.request(ADA, "claim");
  // Two devices of the deployer open the card at once and both start hosting.
  const laptop = new PageHost(HOST, "bbbb");
  const phone = new PageHost(HOST, "aaaa");
  for (const stored of log.updates) {
    laptop.receive(stored);
    phone.receive(stored);
  }
  const fromLaptop = laptop.process(T0);
  const fromPhone = phone.process(T0);
  log.push(HOST, fromLaptop, "host-laptop");
  log.push(HOST, fromPhone, "host-phone");
  for (const stored of log.updates.slice(-2)) {
    laptop.receive(stored);
    phone.receive(stored);
  }
  // Same seq: the lower key wins on every device; the laptop stops.
  assert.equal(phone.hosting(), true);
  assert.equal(laptop.hosting(), false);
  log.request(ADA, "claim");
  laptop.receive(log.updates.at(-1));
  assert.equal(laptop.process(T0 + 10 * MIN), null, "a reader applies nothing");
  assert.equal(laptop.act({ kind: "grant", to: ADA, amount: 5 }, T0).state, null);
  // Members render the elected host's states only.
  const fold = new StateFold();
  for (const stored of log.updates) if (stored.yappers.sender.addr === HOST) fold.add(stored.payload);
  assert.equal(fold.current().hk, "aaaa");
  // A device that opens later, with no key of its own state, never takes over.
  const tablet = new PageHost(HOST, "0000");
  for (const stored of log.updates) tablet.receive(stored);
  assert.equal(tablet.hosting(), false);
});

test("the same log always gives the same state", () => {
  const build = () => {
    const log = new Log();
    const host = new PageHost(HOST, HOST_KEY);
    log.request(ADA, "claim");
    log.request(EMRE, "claim");
    pass(host, log, 0, T0);
    const seen = log.updates.length;
    log.request(EMRE, "transfer", { to: ADA, amount: 3 });
    log.request(ADA, "buy", { item: "elma", n: 1 });
    log.request(ADA, "claim");
    pass(host, log, seen, T0 + 10 * MIN);
    return JSON.stringify(log.updates);
  };
  assert.equal(build(), build());
});

test("admin kinds need the deployer or an admin the deployer named", () => {
  const log = new Log();
  const host = new PageHost(HOST, HOST_KEY);
  log.request(ADA, "claim");
  log.request(EMRE, "claim");
  pass(host, log, 0, T0);
  let seen = log.updates.length;
  log.request(ADA, "grant", { to: EMRE, amount: 50 });
  let state = pass(host, log, seen, T0 + 1);
  assert.equal(row(state, ADA).r.c, "forbidden");
  assert.equal(row(state, EMRE).b, 10);
  // The deployer names Ada an admin (a deployer-signed setting in its state).
  const named = host.act({ kind: "admin", to: ADA, on: true }, T0 + 2);
  log.push(HOST, named.state, "host-laptop");
  assert.deepEqual(readState(named.state).admins, [ADA]);
  seen = log.updates.length;
  log.request(ADA, "grant", { to: EMRE, amount: 50 });
  log.request(ADA, "admin", { to: EMRE, on: true });
  state = pass(host, log, seen, T0 + 3);
  assert.equal(row(state, EMRE).b, 60);
  assert.deepEqual(readState(state).admins, [ADA], "only the deployer names admins");
  // A member's own state update is never trusted as state.
  const forged = { ...state, hk: HOST_KEY, rows: [{ a: EMRE, n: "Emre", b: 999999, e: 0, c: 0, s: {}, r: null }], seq: 999 };
  host.receive({ payload: forged, yappers: { sender: { addr: EMRE, device: "ee-phone" }, sequence: 50 } });
  assert.equal(host.accounts.get(EMRE).account.balance, 60);
  const fold = new StateFold();
  fold.add(state);
  assert.equal(fold.add({ ...forged, hk: "ffff" }), false, "another key's later state is not rendered");
});

test("a new member is refused while the largest state would pass the budget", () => {
  const log = new Log();
  const host = new PageHost(HOST, HOST_KEY);
  // The widest names: four-byte emoji, quotes that JSON escapes, a lone surrogate (dropped).
  const names = ["\u{1F600}".repeat(40), '"'.repeat(40), `\ud800${"\u{1F4A9}".repeat(30)}`];
  let index = 0;
  for (; index < 200; index += 1) {
    log.request(index.toString(16).padStart(64, "0"), "claim", {}, { name: names[index % 3] });
  }
  pass(host, log, 0, T0);
  const members = host.accounts.size;
  assert.ok(members > 10 && members < 200, `${members} members`);
  assert.ok(largestStateBytes([...host.accounts.keys()]) <= LIMITS.STATE_BUDGET);
  // Every member at its largest: four devices each, the longest refusal codes, then the
  // feed full of the widest names.
  let seen = log.updates.length;
  for (const addr of host.accounts.keys()) {
    for (const device of ["w1", "w2", "w3", "w4"]) {
      log.request(addr, "transfer", { to: "z".repeat(128), amount: 1 }, { name: names[0], device: `${device}-${"x".repeat(13)}` });
    }
  }
  let state = pass(host, log, seen, T0 + 1);
  seen = log.updates.length;
  host.act({ kind: "cooldown", minutes: 0 }, T0 + 2);
  for (const addr of [...host.accounts.keys()].slice(0, 8)) log.request(addr, "claim", {}, { name: names[0] });
  state = pass(host, log, seen, T0 + 3);
  const bytes = Buffer.byteLength(JSON.stringify(state));
  assert.ok(bytes <= LIMITS.STATE_BUDGET, `${bytes} bytes`);
  assert.ok(readState(state).rows.every((entry) => [...entry.n].length <= 24));
});

test("the page tells its referee from what it can see", () => {
  assert.equal(modeFrom({ deployer: HOST, selfAddr: HOST, state: null }), MODE.HOST);
  assert.equal(modeFrom({ deployer: HOST, selfAddr: ADA, state: { authority: "bot" } }), MODE.BOT);
  assert.equal(modeFrom({ deployer: HOST, selfAddr: ADA, state: { authority: "page" } }), MODE.PAGE);
  assert.equal(modeFrom({ deployer: HOST, selfAddr: ADA, state: null }), MODE.UNKNOWN);
  assert.equal(modeFromProbe({ spacecoin: 1 }, null), MODE.BOT);
  assert.equal(modeFromProbe(null, "unknown_method"), MODE.PAGE);
  assert.equal(modeFromProbe(null, "host_unavailable"), MODE.UNKNOWN);
});

test("spacecoin.xdc is what build-yapp.mjs builds from yapp/", () => {
  assert.ok(buildXdc().equals(readFileSync(join(here, "spacecoin.xdc"))), "run node build-yapp.mjs");
});
