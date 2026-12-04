// The person-held ledger (yapp/host.js), without a DOM: members send requests sealed to the
// holder, the deployer's holding device answers each with what concerns that member only, sealed
// to the asking device.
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
async function holder(log, { storage = new Storage(), hostKey = "0a" } = {}) {
  const host = new PageHost({ deployer: HOST, storage, hostKey });
  replay(host, log);
  await host.start();
  return host;
}

/** `host` reads all of `log` again (a reload). */
function replay(host, log) {
  for (const stored of log.updates) host.receive(stored);
  host.ready();
  seen.set(host, log.updates.length);
}

/** A holder that announced itself into `log`, so members can seal to it. */
async function announced(log, options) {
  const host = await holder(log, options);
  await pass(host, log);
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

/** Members learn the holder's key from the log. */
async function learn(side, log) {
  for (const stored of log.updates) await side.receive(stored);
}

/** What `side` opens of the log from `from` on. */
async function read(side, log, from = 0) {
  const opened = [];
  for (const stored of log.updates.slice(from)) opened.push(...(await side.receive(stored)));
  return opened;
}

async function send(side, log, kind, params = {}, name = "Ada") {
  if (!side.hostKnown()) await learn(side, log);
  const request = await side.request(kind, params, name);
  assert.ok(request, "the holder announced its key");
  return log.push(side.selfAddr, request);
}

test("a claim, a cooldown, and the answers only their member can read", async () => {
  const log = new Log();
  const ada = await member(addr(1));
  const emre = await member(addr(2));
  const host = await announced(log);
  await send(ada, log, "claim");
  await send(emre, log, "claim", {}, "Emre");
  await pass(host, log, T0);
  await send(ada, log, "claim");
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
  const host = await announced(log);
  const names = ["\u{1F600}".repeat(40), '"'.repeat(40), "\\".repeat(40)];
  const members = [];
  for (let index = 0; index < 500; index += 1) {
    const side = await member(addr(index + 10));
    members.push(side);
    await send(side, log, "claim", {}, names[index % 3]);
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
  const host = await announced(log);
  const ada = await member(addr(1));
  const emre = await member(addr(2));
  await send(ada, log, "claim");
  await send(emre, log, "claim", {}, "Emre");
  await pass(host, log);
  await send(ada, log, "transfer", { to: walletCode(addr(2)), amount: 10 });
  await send(ada, log, "transfer", { to: walletCode(addr(2)), amount: 10 });
  await send(ada, log, "buy", { item: "elma", n: 1 });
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
  let host = await announced(log, { storage });
  await send(ada, log, "claim");
  await pass(host, log);
  // Answered and saved but not yet sent when the device stopped: the answers go out again,
  // and the grant stays applied once.
  await send(deployer, log, "grant", { to: walletCode(addr(1)), amount: 5 }, "Host");
  host.receive(log.updates.at(-1));
  await host.process(T0 + 1); // never published: the device stopped here
  host = await holder(log, { storage });
  assert.equal(host.role(), "host");
  const again = await pass(host, log, T0 + 2);
  assert.equal(again.filter((update) => update.type === "res").length, 1);
  assert.equal(host.ledger.accounts[addr(1)].balance, 15, "the grant applied once");
  host = await holder(log, { storage });
  assert.equal(host.pending(), 0);
  assert.deepEqual(await host.process(T0 + 3), []);
  assert.deepEqual((await read(deployer, log)).map((answer) => [answer.kind, answer.ok]), [["grant", true]]);
  assert.equal((await read(ada, log))[0].balance, 10);
});

test("an exported ledger moves the card to another device, which takes over", async () => {
  const log = new Log();
  const first = await announced(log, { hostKey: "0b" });
  const ada = await member(addr(1));
  await send(ada, log, "claim");
  await pass(first, log);
  const file = first.exportLedger();
  // The deployer's other device has no ledger: it only reads, until it imports the file.
  const second = await holder(log, { hostKey: "0c" });
  assert.equal(second.role(), "reader");
  assert.equal(await second.importLedger(file), true);
  replay(second, log);
  assert.equal(second.role(), "host");
  await pass(second, log, T0 + 10 * MIN);
  await send(ada, log, "claim");
  await pass(second, log, T0 + 10 * MIN);
  assert.equal(second.ledger.accounts[addr(1)].balance, 20, "the first claim is not applied again");
  // The first device sees the higher announcement and stops.
  for (const stored of log.updates) first.receive(stored);
  assert.equal(first.role(), "reader");
  assert.deepEqual(await first.process(T0 + 11 * MIN), []);
  // A restore round trip keeps every balance.
  const restored = await holder(new Log(), { hostKey: "0d" });
  assert.equal(await restored.importLedger(second.exportLedger()), true);
  assert.equal(restored.ledger.accounts[addr(1)].balance, 20);
  assert.equal(JSON.parse(restored.storage.getItem(LEDGER_KEY)).accounts[addr(1)].balance, 20);
});

test("a file exported before its answers went out is not applied twice on import", async () => {
  const log = new Log();
  const first = await announced(log, { hostKey: "0b" });
  const ada = await member(addr(1));
  const emre = await member(addr(2));
  await send(emre, log, "claim", {}, "Emre");
  await send(ada, log, "claim");
  await pass(first, log);
  await send(ada, log, "transfer", { to: walletCode(addr(2)), amount: 10 });
  first.receive(log.updates.at(-1));
  await first.process(T0 + 1); // applied, its answer still in the outbox
  const file = first.exportLedger();
  const second = await holder(log, { hostKey: "0c" });
  assert.equal(await second.importLedger(file), true);
  replay(second, log);
  const updates = await pass(second, log, T0 + 2);
  assert.equal(updates.filter((update) => update.type === "res").length, 1, "the waiting answer goes out");
  assert.deepEqual([second.ledger.accounts[addr(1)].balance, second.ledger.accounts[addr(2)].balance], [0, 20]);
  const answers = await read(ada, log);
  assert.deepEqual(answers.map((answer) => [answer.kind, answer.ok, answer.balance]), [["claim", true, 10], ["transfer", true, 0]]);
});

test("restoring an older file applies the later requests again instead of rolling them back", async () => {
  const log = new Log();
  const storage = new Storage();
  const host = await announced(log, { storage, hostKey: "0b" });
  const ada = await member(addr(1));
  const emre = await member(addr(2));
  await send(ada, log, "claim");
  await send(emre, log, "claim", {}, "Emre");
  await pass(host, log, T0);
  const older = host.exportLedger();
  await send(ada, log, "transfer", { to: walletCode(addr(2)), amount: 4 });
  await send(emre, log, "buy", { item: "elma", n: 0 }, "Emre");
  await pass(host, log, T0 + 1);
  assert.deepEqual([host.ledger.accounts[addr(1)].balance, host.ledger.accounts[addr(2)].balance], [6, 14]);
  // The same device restores the older file: the transfer after it is applied again, once.
  assert.equal(await host.importLedger(older), true);
  replay(host, log);
  await pass(host, log, T0 + 2);
  assert.deepEqual([host.ledger.accounts[addr(1)].balance, host.ledger.accounts[addr(2)].balance], [6, 14]);
  await pass(host, log, T0 + 3);
  assert.equal(host.pending(), 0);
  assert.deepEqual([host.ledger.accounts[addr(1)].balance, host.ledger.accounts[addr(2)].balance], [6, 14]);
  // A reload of the restored holder keeps it.
  const reloaded = await holder(log, { storage, hostKey: "0b" });
  assert.equal(reloaded.pending(), 0);
});

test("two passes at once apply a request once and lose no answer", async () => {
  const log = new Log();
  const host = await announced(log);
  const ada = await member(addr(1));
  const emre = await member(addr(2));
  await send(ada, log, "claim");
  await send(emre, log, "claim", {}, "Emre");
  await pass(host, log);
  await send(ada, log, "transfer", { to: walletCode(addr(2)), amount: 10 });
  host.receive(log.updates.at(-1));
  const published = [];
  const publish = async (update) => {
    await new Promise((resolve) => setTimeout(resolve, 5));
    published.push(update);
    return true;
  };
  const [a, b] = await Promise.all([host.pass(T0 + 1, publish), host.pass(T0 + 1, publish)]);
  assert.deepEqual([a.sent, b.sent], [true, true]);
  assert.deepEqual([host.ledger.accounts[addr(1)].balance, host.ledger.accounts[addr(2)].balance], [0, 20]);
  for (const update of published) log.push(HOST, update);
  const answers = await read(ada, log);
  assert.deepEqual(answers.map((answer) => [answer.kind, answer.ok]), [["claim", true], ["transfer", true]]);
});

test("a member's log replay learns no action, amount or recipient", async () => {
  const log = new Log();
  const host = await announced(log);
  const ada = await member(addr(1));
  const emre = await member(addr(2));
  await send(ada, log, "claim");
  await send(emre, log, "claim", {}, "Emre");
  await pass(host, log);
  await send(ada, log, "transfer", { to: walletCode(addr(2)), amount: 7 });
  await send(ada, log, "buy", { item: "elma", n: 1, max_cost: 25 }, "\u{1F600}".repeat(24));
  await send(emre, log, "balance", {}, "Emre");
  await pass(host, log, T0 + 1);
  const published = log.updates.map((stored) => stored.payload);
  // Everything but keys and ciphertext (random base64 could hold any short word by chance).
  const text = JSON.stringify(published, (key, value) => (["pk", "epk", "iv", "ct"].includes(key) ? "" : value));
  for (const secret of ["transfer", "claim", "buy", "balance", "elma", "Emre", "Ada", "amount", "to_name"]) {
    assert.equal(text.includes(secret), false, `the log shows ${secret}`);
  }
  // Ada's requests and her answers never name the recipient (his code is his address's start).
  const adas = JSON.stringify(
    [
    ...log.updates.filter((stored) => stored.yappers.sender.addr === addr(1)).map((stored) => stored.payload),
    ...published.filter((payload) => payload.type === "res").flatMap((payload) => payload.answers).filter((entry) => entry.to === addr(1)),
    ],
    (key, value) => (["pk", "epk", "iv", "ct"].includes(key) ? "" : value)
  );
  assert.equal(adas.includes(walletCode(addr(2))), false);
  const requests = published.filter((payload) => payload.type === "req");
  assert.deepEqual(Object.keys(requests[0]).sort(), ["ct", "epk", "id", "iv", "pk", "type", "v"]);
  assert.equal(new Set(requests.map((payload) => payload.ct.length)).size, 1, "every request is one size");
  const answers = published.filter((payload) => payload.type === "res").flatMap((payload) => payload.answers);
  assert.equal(answers.length, 5);
  assert.equal(new Set(answers.map((entry) => entry.ct.length)).size, 1, "every answer is one size");
  // A third member replaying the log opens nothing.
  const eve = await member(addr(3));
  for (const payload of requests) eve.sentIds.set(payload.id, "?");
  assert.deepEqual(await read(eve, log), []);
  // The holder opened them all.
  assert.deepEqual((await read(ada, log)).map((answer) => [answer.kind, answer.ok]).slice(1), [["transfer", true], ["buy", false]]);
});

test("a request id another member copies is that member's own request", async () => {
  const log = new Log();
  const host = await announced(log);
  const ada = await member(addr(1));
  const emre = await member(addr(2));
  await send(ada, log, "claim");
  const copied = log.updates.at(-1).payload;
  await learn(emre, log);
  // Emre replays Ada's request id with his own sealed claim; both are answered.
  const own = await emre.request("claim", {}, "Emre");
  emre.sentIds.set(copied.id, "claim");
  log.push(addr(2), { ...own, id: copied.id });
  await pass(host, log);
  assert.deepEqual([host.ledger.accounts[addr(1)].balance, host.ledger.accounts[addr(2)].balance], [10, 10]);
  assert.equal((await read(emre, log))[0].balance, 10);
  assert.equal((await read(ada, log))[0].balance, 10);
});

test("a flood of one sender waits its turn, finished requests leave memory, a failed publish backs off", async () => {
  const log = new Log();
  const storage = new Storage();
  const host = await announced(log, { storage });
  const ada = await member(addr(1));
  const emre = await member(addr(2));
  for (let index = 0; index < 40; index += 1) await send(ada, log, "balance");
  await send(emre, log, "claim", {}, "Emre");
  // Round-robin: Emre's claim is in the first pass; Ada gets at most MAX_PER_SENDER.
  await pass(host, log, T0);
  assert.equal(host.ledger.accounts[addr(2)].balance, 10);
  assert.equal(host.ledger.applied[addr(1)].length, LIMITS.MAX_PER_SENDER);
  assert.equal(host.requests.length, 40 - LIMITS.MAX_PER_SENDER, "done requests left memory");
  while (host.pending() > 0) await pass(host, log, T0);
  assert.equal(host.requests.length, 0);
  // A reload keeps nothing at or below last_serial in memory.
  const reloaded = await holder(log, { storage });
  assert.equal(reloaded.requests.length, 0);
  // A publish that fails keeps the outbox and backs off; the next pass sends it, applied once.
  await send(emre, log, "claim", {}, "Emre");
  reloaded.receive(log.updates.at(-1));
  const failed = await reloaded.pass(T0 + 10 * MIN, () => false);
  assert.deepEqual(failed, { sent: false, retry_ms: 1000 });
  assert.equal(reloaded.ledger.outbox.length, 1);
  assert.deepEqual(await reloaded.pass(T0 + 10 * MIN + 10, () => true), { sent: false, retry_ms: 990 });
  assert.equal((await reloaded.pass(T0 + 10 * MIN + 1000, () => { throw new Error("offline"); })).retry_ms, 2000);
  const sent = [];
  const done = await reloaded.pass(T0 + 10 * MIN + 3000, (update) => sent.push(update));
  assert.equal(done.sent, true);
  assert.equal(sent.filter((update) => update.type === "res").length, 1);
  assert.equal(reloaded.ledger.outbox.length, 0);
  assert.equal(reloaded.ledger.accounts[addr(2)].balance, 20, "applied once");
});

test("a purchase above the price the member saw is refused", async () => {
  const log = new Log();
  const host = await announced(log);
  const ada = await member(addr(1));
  const deployer = await member(HOST);
  await send(deployer, log, "grant", { to: walletCode(addr(1)), amount: 100 }, "Host");
  await send(ada, log, "claim");
  await pass(host, log);
  await send(deployer, log, "grant", { to: walletCode(addr(1)), amount: 100 }, "Host");
  await send(deployer, log, "price", { item: "elma", n: 40 }, "Host");
  await send(ada, log, "buy", { item: "elma", n: 2, max_cost: 50 });
  await pass(host, log, T0 + 1);
  const answers = await read(ada, log);
  assert.deepEqual([answers.at(-1).ok, answers.at(-1).code, answers.at(-1).cost], [false, "price_changed", 80]);
  assert.equal(host.ledger.accounts[addr(1)].elma, 0);
  // An answer about another member names them by name and wallet code.
  const granted = (await read(deployer, log)).findLast((answer) => answer.kind === "grant");
  assert.equal(granted.to_code, walletCode(addr(1)));
  assert.equal(walletCode(addr(1)).length, 12);
});

test("a device that lost its storage cannot hold the card again by itself", async () => {
  const log = new Log();
  const host = await announced(log, { hostKey: "0b" });
  const ada = await member(addr(1));
  await send(ada, log, "claim");
  await pass(host, log);
  const wiped = await holder(log, { hostKey: "0e" });
  assert.equal(wiped.role(), "reader");
  assert.equal(await wiped.start(), false);
});

test("two devices that start the card at once settle on one holder", async () => {
  const log = new Log();
  const a = await holder(new Log(), { hostKey: "0a" });
  const b = await holder(new Log(), { hostKey: "0b" });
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

test("YA-6: a member cannot read another member's sealed request by re-sending its ciphertext", async () => {
  const log = new Log();
  const host = await announced(log);
  const ada = await member(addr(1));
  const emre = await member(addr(2));
  const mallory = await member(addr(3));
  await send(ada, log, "claim");
  await send(emre, log, "claim", {}, "Emre");
  await pass(host, log, T0);
  const sealed = await send(ada, log, "transfer", { to: walletCode(addr(2)), amount: 7 });
  await learn(mallory, log);
  const copy = { ...sealed.payload, id: "f".repeat(24), pk: mallory.keyPair.pk };
  mallory.sentIds.set(copy.id, "");
  log.push(mallory.selfAddr, copy);
  await pass(host, log, T0 + 1);
  const leaked = (await read(mallory, log)).find((answer) => answer.id === copy.id);
  assert.ok(
    !leaked || (leaked.kind === "" && leaked.need === undefined && leaked.to_code === undefined),
    `Mallory read Ada's request: ${JSON.stringify(leaked)}`
  );
});
