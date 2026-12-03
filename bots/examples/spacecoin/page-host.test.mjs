// The person-held ledger (yapp/host.js), without a DOM: members send requests, the deployer's
// holding device answers each with what concerns that member only, sealed to the asking device.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { buildXdc } from "./build-yapp.mjs";
import { LEDGER_KEY, MemberSide, PageHost } from "./yapp/host.js";
import { LIMITS, walletCode } from "./yapp/ledger.js";
import { MODE, modeFrom, modeFromProbe } from "./yapp/mode.js";
import { newKeyPair } from "./yapp/seal.js";

const here = dirname(fileURLToPath(import.meta.url));
const HOST = "h".repeat(64);
const T0 = 1_800_000_000_000;
const MIN = 60_000;
const addr = (index) => index.toString(16).padStart(4, "0").repeat(16);

class Storage {
  constructor() {
    this.held = new Map();
  }
  getItem(key) {
    return this.held.get(key) ?? null;
  }
  setItem(key, value) {
    this.held.set(key, String(value));
  }
}

/** The card's updates as one device stored them, a local serial each. */
class Log {
  constructor() {
    this.updates = [];
  }
  push(sender, payload) {
    const stored = { serial: this.updates.length + 1, payload, yappers: { sender: { addr: sender } } };
    this.updates.push(stored);
    return stored;
  }
}

async function member(selfAddr) {
  return new MemberSide({ selfAddr, deployer: HOST, storage: new Storage(), keyPair: await newKeyPair() });
}

/** A holder device that replayed `log` (and started a ledger when nobody holds one). */
function holder(log, { storage = new Storage(), hostKey = "0a" } = {}) {
  const host = new PageHost({ deployer: HOST, storage, hostKey });
  for (const stored of log.updates) host.receive(stored);
  host.ready();
  host.start();
  seen.set(host, log.updates.length);
  return host;
}

const seen = new WeakMap(); // host -> how much of its log it received

/** One holder pass: its updates stored and fed back, as the bridge echoes them. */
async function pass(host, log, now = T0) {
  for (const stored of log.updates.slice(seen.get(host) ?? 0)) host.receive(stored);
  const updates = await host.process(now);
  for (const update of updates) host.receive(log.push(HOST, update));
  seen.set(host, log.updates.length);
  host.sent();
  return updates;
}

/** What `side` opens of the log from `from` on. */
async function read(side, log, from = 0) {
  const opened = [];
  for (const stored of log.updates.slice(from)) opened.push(...(await side.receive(stored)));
  return opened;
}

function send(side, log, kind, params = {}, name = "Ada") {
  return log.push(side.selfAddr, side.request(kind, params, name));
}

test("a claim, a cooldown, and the answers only their member can read", async () => {
  const log = new Log();
  const ada = await member(addr(1));
  const emre = await member(addr(2));
  const host = holder(log);
  send(ada, log, "claim");
  send(emre, log, "claim", {}, "Emre");
  await pass(host, log, T0);
  send(ada, log, "claim");
  await pass(host, log, T0 + MIN);
  const opened = await read(ada, log);
  assert.deepEqual(
    opened.map((answer) => [answer.kind, answer.ok, answer.code, answer.balance]),
    [["claim", true, "", 10], ["claim", false, "cooldown", 10]]
  );
  assert.equal(opened[1].wait_ms, 4 * MIN);
  // Emre opens only his own answer; Ada's are sealed to Ada's device.
  const forEmre = await read(emre, log);
  assert.deepEqual(forEmre.map((answer) => answer.balance), [10]);
  const published = JSON.stringify(log.updates.map((stored) => stored.payload));
  assert.equal(/"(balance|elma|accounts)"/.test(published), false, "no update carries a balance");
  // Even entries addressed to him, sealed to Ada, open nothing for Emre.
  const sealed = log.updates.find((stored) => stored.payload.type === "res").payload;
  const forged = { ...sealed, answers: sealed.answers.map((entry) => ({ ...entry, to: addr(2) })) };
  for (const entry of forged.answers) emre.sentIds.set(entry.id, "claim");
  assert.deepEqual(await emre.receive({ serial: 99, payload: forged, yappers: { sender: { addr: HOST } } }), []);
});

test("five hundred members with the widest names: every update stays under the limit", async () => {
  const log = new Log();
  const host = holder(log);
  const names = ["\u{1F600}".repeat(40), '"'.repeat(40), "\\".repeat(40)];
  const members = [];
  for (let index = 0; index < 500; index += 1) {
    const side = await member(addr(index + 10));
    members.push(side);
    send(side, log, "claim", {}, names[index % 3]);
  }
  let passes = 0;
  for (;;) {
    const updates = await pass(host, log, T0);
    if (!updates.some((update) => update.type === "res")) break;
    for (const update of updates) {
      assert.ok(Buffer.byteLength(JSON.stringify(update)) <= LIMITS.UPDATE_BUDGET, "within the budget");
    }
    passes += 1;
  }
  assert.equal(passes, Math.ceil(500 / LIMITS.MAX_PER_PASS));
  assert.equal(Object.keys(host.ledger.accounts).length, 500, "no member cap");
  for (const side of members.slice(0, 50)) {
    const [answer] = await read(side, log);
    assert.equal(answer.balance, 10);
  }
});

test("concurrent requests never double-spend", async () => {
  const log = new Log();
  const host = holder(log);
  const ada = await member(addr(1));
  const emre = await member(addr(2));
  send(ada, log, "claim");
  send(emre, log, "claim", {}, "Emre");
  await pass(host, log);
  send(ada, log, "transfer", { to: walletCode(addr(2)), amount: 10 });
  send(ada, log, "transfer", { to: walletCode(addr(2)), amount: 10 });
  send(ada, log, "buy", { item: "elma", n: 1 });
  await pass(host, log, T0 + 1);
  const answers = (await read(ada, log)).slice(1);
  assert.deepEqual(answers.map((answer) => [answer.ok, answer.code]), [[true, ""], [false, "insufficient"], [false, "insufficient"]]);
  assert.equal(answers[0].to_name, "Emre");
  assert.deepEqual([host.ledger.accounts[addr(1)].balance, host.ledger.accounts[addr(2)].balance], [0, 20]);
});

test("a restarted holder resumes from its storage and never applies a request twice", async () => {
  const log = new Log();
  const storage = new Storage();
  const ada = await member(addr(1));
  const deployer = await member(HOST);
  let host = holder(log, { storage });
  send(ada, log, "claim");
  await pass(host, log);
  // Answered and saved but not yet sent when the device stopped: the answers go out again,
  // and the grant stays applied once.
  send(deployer, log, "grant", { to: walletCode(addr(1)), amount: 5 }, "Host");
  host.receive(log.updates.at(-1));
  await host.process(T0 + 1); // never published: the device stopped here
  host = holder(log, { storage });
  assert.equal(host.role(), "host");
  const again = await pass(host, log, T0 + 2);
  assert.equal(again.filter((update) => update.type === "res").length, 1);
  assert.equal(host.ledger.accounts[addr(1)].balance, 15, "the grant applied once");
  host = holder(log, { storage });
  assert.equal(host.pending(), 0);
  assert.deepEqual(await host.process(T0 + 3), []);
  assert.deepEqual((await read(deployer, log)).map((answer) => [answer.kind, answer.ok]), [["grant", true]]);
  assert.equal((await read(ada, log))[0].balance, 10);
});

test("an exported ledger moves the card to another device, which takes over", async () => {
  const log = new Log();
  const first = holder(log, { hostKey: "0b" });
  const ada = await member(addr(1));
  send(ada, log, "claim");
  await pass(first, log);
  const file = first.exportLedger();
  assert.equal(file.includes("outbox"), false);
  // The deployer's other device has no ledger: it only reads, until it imports the file.
  const second = holder(log, { hostKey: "0c" });
  assert.equal(second.role(), "reader");
  assert.equal(second.importLedger(file), true);
  assert.equal(second.role(), "host");
  send(ada, log, "claim");
  await pass(second, log, T0 + 10 * MIN);
  assert.equal(second.ledger.accounts[addr(1)].balance, 20, "the first claim is not applied again");
  // The first device sees the higher announcement and stops.
  for (const stored of log.updates) first.receive(stored);
  assert.equal(first.role(), "reader");
  assert.deepEqual(await first.process(T0 + 11 * MIN), []);
  // A restore round trip keeps every balance.
  const restored = holder(new Log(), { hostKey: "0d" });
  assert.equal(restored.importLedger(second.exportLedger()), true);
  assert.equal(restored.ledger.accounts[addr(1)].balance, 20);
  assert.equal(JSON.parse(restored.storage.getItem(LEDGER_KEY)).accounts[addr(1)].balance, 20);
});

test("a device that lost its storage cannot hold the card again by itself", async () => {
  const log = new Log();
  const host = holder(log, { hostKey: "0b" });
  const ada = await member(addr(1));
  send(ada, log, "claim");
  await pass(host, log);
  const wiped = holder(log, { hostKey: "0e" });
  assert.equal(wiped.role(), "reader");
  assert.equal(wiped.start(), false);
});

test("two devices that start the card at once settle on one holder", async () => {
  const log = new Log();
  const a = holder(new Log(), { hostKey: "0a" });
  const b = holder(new Log(), { hostKey: "0b" });
  for (const update of await a.process(T0)) log.push(HOST, update);
  for (const update of await b.process(T0)) log.push(HOST, update);
  for (const stored of log.updates) {
    a.receive(stored);
    b.receive(stored);
  }
  assert.deepEqual([a.role(), b.role()], ["host", "reader"]);
});

test("the page tells its holder from what it can see", () => {
  assert.equal(modeFrom({ deployer: HOST, selfAddr: HOST, botInfo: null }), MODE.HOST);
  assert.equal(modeFrom({ deployer: HOST, selfAddr: addr(1), botInfo: { seq: 1 } }), MODE.BOT);
  assert.equal(modeFrom({ deployer: HOST, selfAddr: addr(1), botInfo: null }), MODE.UNKNOWN);
  assert.equal(modeFromProbe({ spacecoin: 1 }, null), MODE.BOT);
  assert.equal(modeFromProbe(null, "unknown_method"), MODE.PAGE);
  assert.equal(modeFromProbe(null, "host_unavailable"), MODE.UNKNOWN);
});

test("spacecoin.xdc is what build-yapp.mjs builds from yapp/", () => {
  assert.ok(buildXdc().equals(readFileSync(join(here, "spacecoin.xdc"))), "run node build-yapp.mjs");
});
