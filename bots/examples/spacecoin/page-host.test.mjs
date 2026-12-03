// The in-page host referee (yapp/host.js) and the shared rules (yapp/ledger.js), without a DOM:
// a person deploys Spacecoin, members send request updates, the deployer's page applies them.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { buildXdc } from "./build-yapp.mjs";
import { PageHost, requestUpdate } from "./yapp/host.js";
import { readState } from "./yapp/ledger.js";
import { MODE, modeFrom, modeFromProbe } from "./yapp/mode.js";

const here = dirname(fileURLToPath(import.meta.url));
const HOST = "h".repeat(64);
const ADA = "a".repeat(64);
const EMRE = "e".repeat(64);
const T0 = 1_800_000_000_000;
const MIN = 60_000;

/** One stored update as a page receives it: host-verified sender and per-author sequence. */
function update(addr, sequence, payload) {
  return { payload, yappers: { sender: { addr, device: addr }, sequence } };
}

/** A member log: each member's requests carry that member's own growing sequence. */
class Log {
  constructor() {
    this.updates = [];
    this.sequences = new Map();
  }
  push(addr, payload) {
    const sequence = (this.sequences.get(addr) ?? 0) + 1;
    this.sequences.set(addr, sequence);
    const stored = update(addr, sequence, payload);
    this.updates.push(stored);
    return stored;
  }
  request(addr, kind, params = {}, name = addr === ADA ? "Ada" : "Emre") {
    return this.push(addr, requestUpdate(kind, params, name));
  }
}

/** The host's pass: every new update received, then the queue applied and published. */
function pass(host, log, from, now) {
  for (const stored of log.updates.slice(from)) host.receive(stored);
  const state = host.process(now);
  if (state) log.push(HOST, state);
  return state;
}

function row(state, addr) {
  return readState(state)?.rows.find((entry) => entry.a === addr) ?? null;
}

test("a cooldown refusal is the host's answer in the member's row", () => {
  const log = new Log();
  const host = new PageHost(HOST);
  log.request(ADA, "claim");
  let state = pass(host, log, 0, T0);
  assert.equal(row(state, ADA).b, 10);
  assert.deepEqual(row(state, ADA).r, { k: "claim", ok: true, c: "", w: 0, q: 1 });
  let seen = log.updates.length;
  log.request(ADA, "claim");
  state = pass(host, log, seen, T0 + MIN);
  assert.equal(row(state, ADA).b, 10, "no second grant inside the cooldown");
  assert.deepEqual(row(state, ADA).r, { k: "claim", ok: false, c: "cooldown", w: 4 * MIN, q: 2 });
  seen = log.updates.length;
  log.request(ADA, "claim");
  state = pass(host, log, seen, T0 + 5 * MIN);
  assert.equal(row(state, ADA).b, 20, "the cooldown is over at five minutes, host time");
});

test("concurrent requests never double-spend", () => {
  const log = new Log();
  const host = new PageHost(HOST);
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
  const host = new PageHost(HOST);
  for (const stored of log.updates) host.receive(stored);
  assert.equal(host.pending(), 3, "three requests wait for the host");
  // Emre's transfer names Ada, who has a row only once her claim is applied: arrival order.
  const state = host.process(T0 + 60 * MIN);
  log.push(HOST, state);
  assert.equal(row(state, ADA).b, 14);
  assert.equal(row(state, EMRE).b, 6);
  assert.equal(row(state, ADA).c, T0 + 60 * MIN, "judged at the host's own time");

  // The host opens the Yapp again: the whole log replays into a fresh page.
  const reopened = new PageHost(HOST);
  for (const stored of log.updates) reopened.receive(stored);
  assert.equal(reopened.pending(), 0, "every request is already answered");
  assert.equal(reopened.process(T0 + 61 * MIN), null);
  assert.deepEqual(reopened.rows(), host.rows());
});

test("the same log always gives the same state", () => {
  const build = () => {
    const log = new Log();
    const host = new PageHost(HOST);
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
  const host = new PageHost(HOST);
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
  log.push(HOST, named.state);
  assert.deepEqual(readState(named.state).admins, [ADA]);
  seen = log.updates.length;
  log.request(ADA, "grant", { to: EMRE, amount: 50 });
  log.request(ADA, "admin", { to: EMRE, on: true });
  state = pass(host, log, seen, T0 + 3);
  assert.equal(row(state, EMRE).b, 60);
  assert.deepEqual(readState(state).admins, [ADA], "only the deployer names admins");
  // A member's own state update is never trusted as state.
  const forged = { ...state, rows: [{ a: EMRE, n: "Emre", b: 999999, e: 0, c: 0, s: 99, r: null }], seq: 999 };
  host.receive(update(EMRE, 50, forged));
  assert.equal(host.accounts.get(EMRE).account.balance, 60);
});

test("the published state stays one update and the ledger refuses past its size", () => {
  const log = new Log();
  const host = new PageHost(HOST);
  for (let index = 0; index < 70; index += 1) {
    log.request(index.toString(16).padStart(64, "0"), "claim", {}, "x".repeat(40));
  }
  const state = pass(host, log, 0, T0);
  assert.equal(readState(state).rows.length, 60);
  assert.ok(Buffer.byteLength(JSON.stringify(state)) <= 16_000, "fits sendUpdateMaxSize");
  assert.ok(readState(state).rows.every((entry) => entry.n.length <= 24));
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
