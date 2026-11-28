import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const script = join(here, "boncuk-bot.mjs");
const BOT = "b".repeat(64);
const ADA = "a".repeat(64);
const EMRE = "e".repeat(64);

class FakeServer {
  constructor({ kv = new Map() } = {}) {
    this.kv = kv;
    this.updates = [];
    this.pending = [];
    this.waiters = [];
    this.stderr = "";
    this.closed = false;
    this.child = spawn(process.execPath, [script], {
      stdio: ["pipe", "pipe", "pipe"],
      windowsHide: true,
    });
    createInterface({ input: this.child.stdout }).on("line", (line) => this._line(line));
    this.child.stderr.on("data", (chunk) => { this.stderr += chunk; });
    this.child.on("exit", () => { this.closed = true; });
  }
  send(message) { if (!this.closed) this.child.stdin.write(`${JSON.stringify(message)}\n`); }
  reply(request, result = {}) { this.send({ v: 1, type: "reply", id: request.id, ok: true, result }); }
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
        this.reply(request, { instance: "i1", message_id: "m1", self_addr: "s".repeat(32) });
        return;
      case "kv_get": this.reply(request, { value: this.kv.get(request.key) ?? null }); return;
      case "kv_set":
        this.kv.set(request.key, JSON.parse(JSON.stringify(request.value)));
        this.reply(request);
        return;
      case "kv_list": {
        const prefix = request.prefix ?? "";
        const all = [...this.kv.keys()].filter((key) => key.startsWith(prefix)).sort();
        const start = request.after ? all.findIndex((key) => key > request.after) : 0;
        const at = start < 0 ? all.length : start;
        const limit = request.limit ?? 100;
        const page = all.slice(at, at + limit);
        this.reply(request, { keys: page, next: page.length === limit ? page[page.length - 1] : null });
        return;
      }
      case "update_yapp": case "declare_host": case "register_commands": case "send_message":
        this.reply(request);
        return;
      default: this.reply(request);
    }
  }
  next(type, match = () => true, timeout = 5000) {
    const found = this.pending.findIndex((request) => request.type === type && match(request));
    if (found >= 0) return Promise.resolve(this.pending.splice(found, 1)[0]);
    return new Promise((resolve, reject) => {
      const waiter = { type, match, timer: null, resolve, reject };
      waiter.timer = setTimeout(
        () => reject(new Error(`timed out waiting for ${type}\n${this.stderr}`)),
        timeout
      );
      this.waiters.push(waiter);
    });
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

function hello() { return { v: 1, type: "hello", bot: "boncuk-bot", account: BOT, spaces: [] }; }
function command() {
  return {
    v: 1, type: "event", event: "command", space: "s", channel: "c", thread: null,
    name: "boncuk", args: "", options: {},
    message: { id: "cmd", author: { account: ADA, name: "Ada", bot: false }, text: "/boncuk", reply_to: null, attachments: [], created_at_ms: 0 },
  };
}
function claim(sender, serial, op) {
  return {
    v: 1, type: "event", event: "yapp_update", space: "s", channel: "c", thread: null,
    instance: "i1", sender, sender_addr: String(serial).padStart(32, "0"),
    payload: { v: 1, type: "claim", kind: "claim", op }, serial, author_serial: serial,
  };
}
async function until(check, timeout = 30000) {
  const deadline = Date.now() + timeout;
  for (;;) {
    const value = check();
    if (value) return value;
    if (Date.now() >= deadline) throw new Error("condition timed out");
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}
async function startGame(server) {
  server.send(hello());
  server.reply(await server.next("register_commands"));
  server.send(command());
  server.reply(await server.next("send_yapp"));
  await server.next("update_yapp", (r) => r.payload.total === 0);
}

test("claims build a private ledger and publish no account id", async (t) => {
  const server = new FakeServer();
  t.after(() => server.close());
  await startGame(server);

  server.send(claim(ADA, 1, "ada-1"));
  await until(() => server.kv.get("boncuk:i1")?.total === 1);
  server.send(claim(ADA, 2, "ada-2")); // cooldown
  server.send(claim(EMRE, 3, "emre-1"));
  await until(() => server.kv.get("boncuk:i1")?.total === 2);

  const published = JSON.stringify(server.updates.map((update) => update.payload));
  for (const account of [ADA, EMRE]) {
    assert.equal(published.includes(account), false, "no raw account id");
    assert.equal(published.includes(account.slice(0, 8)), false, "no account prefix");
  }

  server.send({
    v: 1, type: "event", event: "interaction", kind: "yapp_call",
    space: "s", channel: "c", thread: null, call_id: "1".repeat(32),
    sender: ADA, sender_addr: "p".repeat(32), sender_device: "d".repeat(64),
    roles: [], message: "m1", instance: "i1", method: "balance", params: {},
  });
  const answer = await server.next("interaction_reply");
  assert.deepEqual(answer.result, { balance: 1 });
  server.reply(answer);
});

test("a thousand claimers stay one small value each", async (t) => {
  const server = new FakeServer();
  t.after(() => server.close());
  await startGame(server);

  for (let index = 0; index < 1000; index += 1) {
    const account = index.toString(16).padStart(64, "0");
    server.send(claim(account, index + 1, `op-${index}`));
  }
  const record = await until(() => {
    const held = server.kv.get("boncuk:i1");
    return held?.total === 1000 ? held : null;
  });
  assert.equal(record.claims, 1000);
  assert.equal(record.seen.length <= 32, true);
  const values = [...server.kv.entries()];
  assert.equal(values.length, 1001);
  for (const [key, value] of values) {
    assert.ok(Buffer.byteLength(JSON.stringify(value)) < 64 * 1024, key);
  }
});

test("a restart derives the totals from the member keys", async (t) => {
  const kv = new Map();
  kv.set("boncuk:i1", {
    v: 1, instance: "i1", space: "s", channel: "c", message_id: "m1",
    self_addr: "s".repeat(32), total: 0, claims: 0, seen: [], last_serial: 0,
    updated_at: 1,
  });
  kv.set(`boncuk:i1:m:${ADA}`, {
    v: 1, balance: 3, claims: 3, cooldown_until: 0, last_op: "old",
  });
  const server = new FakeServer({ kv });
  t.after(() => server.close());
  server.send(hello());
  server.reply(await server.next("register_commands"));
  const record = await until(() => {
    const held = kv.get("boncuk:i1");
    return held?.total === 3 ? held : null;
  });
  assert.equal(record.claims, 3);
});

test("a restarted bot resumes the game and its balances", async (t) => {
  const kv = new Map();
  const first = new FakeServer({ kv });
  await startGame(first);
  first.send(claim(ADA, 1, "ada-1"));
  await until(() => kv.get("boncuk:i1")?.total === 1);
  await first.close();

  const second = new FakeServer({ kv });
  t.after(() => second.close());
  second.send(hello());
  second.reply(await second.next("register_commands"));
  const declaration = await second.next("declare_host");
  second.reply(declaration);
  second.send(claim(EMRE, 2, "emre-1"));
  await until(() => kv.get("boncuk:i1")?.total === 2);

  second.send({
    v: 1, type: "event", event: "interaction", kind: "yapp_call",
    space: "s", channel: "c", thread: null, call_id: "2".repeat(32),
    sender: ADA, sender_addr: "p".repeat(32), sender_device: "d".repeat(64),
    roles: [], message: "m1", instance: "i1", method: "balance", params: {},
  });
  const answer = await second.next("interaction_reply");
  assert.deepEqual(answer.result, { balance: 1 });
  second.reply(answer);
});
