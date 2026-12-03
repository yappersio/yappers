// The Spacecoin bot against a fake server: the card's host calls and /coin commands share one
// ledger in kv, the bot is the only authority, nothing double-spends, a restart resumes.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { readState } from "./yapp/ledger.js";

const here = dirname(fileURLToPath(import.meta.url));
const script = join(here, "spacecoin-bot.mjs");
const BOT = "b".repeat(64);
const OWNER = "0f".repeat(32);
const ADA = "a1".repeat(32);
const EMRE = "e1".repeat(32);
const ROLE = "77".repeat(32);
const MEMBERS = {
  [OWNER]: { account: OWNER, name: "Owner", owner: true, admin: false, roles: [], bot: false },
  [ADA]: { account: ADA, name: "Ada", owner: false, admin: false, roles: [], bot: false },
  [EMRE]: { account: EMRE, name: "Emre", owner: false, admin: false, roles: [ROLE], bot: false },
};
const addrOf = (account) => `addr-${account.slice(0, 4)}`.padEnd(64, "0");

class FakeServer {
  constructor({ kv = new Map() } = {}) {
    this.kv = kv;
    this.updates = [];
    this.pending = [];
    this.waiters = [];
    this.stderr = "";
    this.closed = false;
    this.calls = 0;
    this.child = spawn(process.execPath, [script], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
    createInterface({ input: this.child.stdout }).on("line", (line) => this._line(line));
    this.child.stderr.on("data", (chunk) => { this.stderr += chunk; });
    this.child.on("exit", () => { this.closed = true; });
  }
  send(message) { if (!this.closed) this.child.stdin.write(`${JSON.stringify(message)}\n`); }
  reply(request, result = {}) { this.send({ v: 1, type: "reply", id: request.id, ok: true, result }); }
  fail(request, error) { this.send({ v: 1, type: "reply", id: request.id, ok: false, error, message: error }); }
  _line(line) {
    let request;
    try { request = JSON.parse(line); } catch { return; }
    if (!request || request.type === "pong") return;
    if (request.type === "update_yapp") this.updates.push(request);
    this._answer(request);
    for (let index = 0; index < this.waiters.length; index += 1) {
      const waiter = this.waiters[index];
      if (waiter.type === request.type && waiter.match(request)) {
        this.waiters.splice(index, 1);
        clearTimeout(waiter.timer);
        waiter.resolve(request);
        return;
      }
    }
    this.pending.push(request);
  }
  _answer(request) {
    switch (request.type) {
      case "send_yapp":
        this.reply(request, { instance: "i1", message_id: "m1", self_addr: "s".repeat(64) });
        return;
      case "get_member": {
        const member = MEMBERS[request.account];
        if (member) this.reply(request, { member });
        else this.fail(request, "not_found");
        return;
      }
      case "kv_get": this.reply(request, { value: this.kv.get(request.key) ?? null }); return;
      case "kv_set":
        this.kv.set(request.key, JSON.parse(JSON.stringify(request.value)));
        this.reply(request);
        return;
      case "kv_list": {
        const prefix = request.prefix ?? "";
        const all = [...this.kv.keys()].filter((key) => key.startsWith(prefix)).sort();
        const at = request.after ? all.findIndex((key) => key > request.after) : 0;
        const limit = request.limit ?? 100;
        const page = all.slice(at < 0 ? all.length : at, (at < 0 ? all.length : at) + limit);
        this.reply(request, { keys: page, next: page.length === limit ? page[page.length - 1] : null });
        return;
      }
      default: this.reply(request);
    }
  }
  next(type, match = () => true, timeout = 5000) {
    const found = this.pending.findIndex((request) => request.type === type && match(request));
    if (found >= 0) return Promise.resolve(this.pending.splice(found, 1)[0]);
    return new Promise((resolve, reject) => {
      const waiter = { type, match, timer: null, resolve, reject };
      waiter.timer = setTimeout(() => reject(new Error(`timed out waiting for ${type}\n${this.stderr}`)), timeout);
      this.waiters.push(waiter);
    });
  }
  /** A member's /coin command; resolves with the bot's reply text. */
  async coin(account, args, mentions = []) {
    const id = `cmd${++this.calls}`;
    this.send({
      v: 1, type: "event", event: "command", space: "s", channel: "c", thread: null,
      name: "coin", args, options: {}, mentions: { users: mentions, roles: [], everyone: false }, invoker: { account, name: MEMBERS[account]?.name ?? "", bot: false },
      message: { id, author: { account, name: "", bot: false }, text: `/coin ${args}`, reply_to: null, attachments: [], created_at_ms: 0 },
    });
    const sent = await this.next("send_message", (request) => request.reply_to === id);
    return sent.text;
  }
  /** A member's host call from the card; resolves with the bot's result. */
  async call(account, method, params = {}) {
    const callId = (++this.calls).toString(16).padStart(32, "0");
    this.send({
      v: 1, type: "event", event: "interaction", kind: "yapp_call", space: "s", channel: "c", thread: null,
      call_id: callId, sender: account, sender_addr: addrOf(account), sender_device: "d".repeat(64),
      roles: MEMBERS[account]?.roles ?? [], message: "m1", instance: "i1", method, params,
    });
    const answer = await this.next("interaction_reply", (request) => request.call_id === callId);
    return answer.result ?? { error: answer.error };
  }
  lastState() {
    return readState(this.updates[this.updates.length - 1]?.payload);
  }
  async close() {
    if (this.closed) return;
    this.child.stdin.end();
    this.child.kill();
    await new Promise((resolve) => {
      if (this.closed) return resolve();
      this.child.once("exit", resolve);
      setTimeout(resolve, 1000);
    });
  }
}

async function boot(server) {
  server.send({ v: 1, type: "hello", bot: "spacecoin", account: BOT, spaces: [] });
  const registered = await server.next("register_commands");
  assert.deepEqual(registered.commands.map((command) => command.name), ["coin"]);
}

async function started(t, kv) {
  const server = new FakeServer({ kv });
  t.after(() => server.close());
  await boot(server);
  assert.match(await server.coin(ADA, "start"), /ready/);
  return server;
}

test("the card's claim grants once per cooldown and the bot publishes the state", async (t) => {
  const server = await started(t);
  const posted = await server.next("send_yapp");
  assert.equal(posted.yapp, "package:spacecoin.xdc");
  const info = await server.call(ADA, "info");
  assert.equal(info.spacecoin, 1, "the page's probe finds a Spacecoin bot");
  const first = await server.call(ADA, "claim");
  assert.equal(first.ok, true);
  assert.equal(first.balance, 10);
  const second = await server.call(ADA, "claim");
  assert.equal(second.ok, false);
  assert.equal(second.code, "cooldown");
  assert.ok(second.wait_ms > 4 * 60_000 && second.wait_ms <= 5 * 60_000);
  const state = server.lastState();
  assert.equal(state.authority, "bot");
  assert.deepEqual(state.rows.map((row) => [row.a, row.b]), [[addrOf(ADA), 10]]);
  const published = JSON.stringify(server.updates.map((update) => update.payload));
  assert.equal(published.includes(ADA), false, "no account id is published");
});

test("shop, transfers and admin commands share the one ledger", async (t) => {
  const server = await started(t);
  await server.call(ADA, "claim");
  const poor = await server.call(ADA, "buy", { item: "elma", n: 1 });
  assert.equal(poor.ok, false);
  assert.equal(poor.code, "insufficient");
  assert.match(await server.coin(ADA, "buy elma"), /Not enough coins/);

  // Only the Space owner, an Admin or a Spacecoin admin role.
  assert.match(await server.coin(ADA, `grant @${ADA} 100`), /Only the Space owner/);
  assert.match(await server.coin(OWNER, `grant @${ADA} 100`), /Granted 100: they have 110/);
  const bought = await server.call(ADA, "buy", { item: "elma", n: 2 });
  assert.deepEqual([bought.ok, bought.balance, bought.elma], [true, 60, 2]);
  assert.match(await server.coin(ADA, "buy elma 1"), /35 coins and 3 elma/);

  assert.match(await server.coin(ADA, `transfer @${EMRE} 15`), /you have 20/);
  assert.match(await server.coin(ADA, `balance @${EMRE}`), /15 coins/);
  // A typed `@Name` is the event's mention.
  assert.match(await server.coin(ADA, "transfer @Emre 1", [BOT, EMRE]), /you have 19/);
  assert.match(await server.coin(ADA, `transfer @${EMRE} -1`), /^Usage/);
  await server.coin(EMRE, `transfer @${ADA} 1`);
  assert.match(await server.coin(ADA, `transfer @${EMRE} 999`), /Not enough coins/);
  // Emre opens the card: the card pays by address.
  await server.call(EMRE, "info");
  await server.call(EMRE, "claim");
  const paid = await server.call(ADA, "transfer", { to: addrOf(EMRE), amount: 5 });
  assert.deepEqual([paid.ok, paid.balance], [true, 15]);

  // A role the bot reads: the owner names Emre's role, Emre may then grant.
  assert.match(await server.coin(EMRE, `price elma 5`), /Only the Space owner/);
  assert.match(await server.coin(OWNER, `role ${ROLE}`), /is now a Spacecoin admin/);
  assert.match(await server.coin(EMRE, "price elma 5"), /Elma now costs 5/);
  assert.match(await server.coin(EMRE, "cooldown 0"), /wait 0 min/);
  assert.equal((await server.call(EMRE, "claim")).ok, true, "no cooldown any more");
  assert.match(await server.coin(OWNER, `reset @${ADA}`), /reset/);
  assert.match(await server.coin(ADA, "balance"), /You have 0 coins and 0 elma/);
  const state = server.lastState();
  assert.equal(state.config.prices.elma, 5);
  assert.equal(state.config.cooldown_ms, 0);
  assert.match(await server.coin(ADA, "fly"), /^Usage/);
});

test("concurrent spends never double-spend", async (t) => {
  const server = await started(t);
  await server.coin(OWNER, `grant @${ADA} 20`);
  await server.call(EMRE, "info");
  await server.call(EMRE, "claim");
  const spends = await Promise.all([
    server.call(ADA, "transfer", { to: addrOf(EMRE), amount: 10 }),
    server.call(ADA, "buy", { item: "elma", n: 1 }),
    server.coin(ADA, `transfer @${OWNER} 10`),
    server.call(ADA, "transfer", { to: addrOf(EMRE), amount: 10 }),
  ]);
  const succeeded = spends.filter((answer) =>
    typeof answer === "string" ? answer.startsWith("Sent") : answer.ok
  ).length;
  const ada = server.kv.get(`sc:s:a:${ADA}`);
  const emre = server.kv.get(`sc:s:a:${EMRE}`);
  const owner = server.kv.get(`sc:s:a:${OWNER}`);
  assert.ok(ada.balance >= 0);
  assert.equal(ada.balance + ada.elma * 25 + (emre.balance - 10) + (owner?.balance ?? 0), 20, "nothing made or lost");
  assert.equal(succeeded, 2, "20 coins pay for exactly two transfers of 10");
  assert.equal(ada.balance, 0);
});

test("a restarted bot resumes the ledger and the card", async (t) => {
  const kv = new Map();
  const first = new FakeServer({ kv });
  await boot(first);
  await first.coin(ADA, "start");
  await first.call(ADA, "claim");
  await first.close();

  const second = new FakeServer({ kv });
  t.after(() => second.close());
  await boot(second);
  const declared = await second.next("declare_host", (request) => request.yapp.length >= 4);
  assert.deepEqual(declared.yapp.map((method) => method.method).sort(), ["buy", "claim", "info", "transfer"]);
  const again = await second.call(ADA, "claim");
  assert.equal(again.code, "cooldown", "the cooldown survived the restart");
  assert.match(await second.coin(ADA, "balance"), /You have 10 coins/);
});
