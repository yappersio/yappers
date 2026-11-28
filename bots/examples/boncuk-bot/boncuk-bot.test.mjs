import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const script = join(here, "boncuk-bot.mjs");

class FakeServer {
  constructor() {
    this.child = spawn(process.execPath, [script], {
      stdio: ["pipe", "pipe", "pipe"],
      windowsHide: true,
    });
    this.pending = [];
    this.waiters = [];
    this.kv = new Map();
    this.instances = 1;
    this.stderr = "";
    this.closed = false;
    createInterface({ input: this.child.stdout }).on("line", (line) => this._line(line));
    this.child.stderr.on("data", (chunk) => { this.stderr += chunk; });
    this.child.on("exit", (code) => {
      this.closed = true;
      for (const waiter of this.waiters.splice(0)) waiter.reject(new Error(`bot exited ${code}\n${this.stderr}`));
    });
  }
  send(message) { if (!this.closed) this.child.stdin.write(`${JSON.stringify(message)}\n`); }
  reply(request, result = {}) { this.send({ v: 1, type: "reply", id: request.id, ok: true, result }); }
  _line(line) {
    let request;
    try { request = JSON.parse(line); } catch { return; }
    if (!request || request.type === "pong") return;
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
        this.reply(request, { instance: `i${this.instances++}`, message_id: `m${this.instances}` });
        return;
      case "kv_get":
        this.reply(request, { value: this.kv.get(request.key) ?? null });
        return;
      case "kv_set":
        this.kv.set(request.key, JSON.parse(JSON.stringify(request.value)));
        this.reply(request);
        return;
      case "update_yapp":
      case "declare_host":
      case "register_commands":
      case "send_message":
        this.reply(request);
        return;
      default:
        this.reply(request);
    }
  }
  next(type, match = () => true, timeout = 5000) {
    const found = this.pending.findIndex((request) => request.type === type && match(request));
    if (found >= 0) return Promise.resolve(this.pending.splice(found, 1)[0]);
    return new Promise((resolve, reject) => {
      const waiter = { type, match, timer: null, resolve, reject };
      waiter.timer = setTimeout(
        () => reject(new Error(`timed out waiting for ${type}
${this.stderr}`)),
        timeout
      );
      this.waiters.push(waiter);
    });
  }
  async close() {
    if (this.closed) return;
    this.child.stdin.end();
    this.child.kill();
    await new Promise((resolve) => this.child.once("exit", resolve));
  }
}

const BOT = "b".repeat(64);
const ADA = "a".repeat(64);
const EMRE = "e".repeat(64);

function hello() {
  return { v: 1, type: "hello", bot: "boncuk-bot", account: BOT, spaces: [] };
}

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
    instance: "i1", sender, payload: { v: 1, type: "claim", kind: "claim", op }, serial, author_serial: serial,
  };
}

test("claims build the ledger and a balance answers the verified sender", async (t) => {
  const server = new FakeServer();
  t.after(() => server.close());
  server.send(hello());
  const registered = await server.next("register_commands");
  server.reply(registered);

  server.send(command());
  const sent = await server.next("send_yapp");
  assert.equal(sent.yapp, "package:boncuk.xdc");
  server.reply(sent, { instance: "i1", message_id: "m1" });

  const initial = await server.next("update_yapp");
  assert.equal(initial.instance, "i1");
  assert.equal(initial.payload.total, 0);
  server.reply(initial);
  const declaration = await server.next("declare_host");
  assert.equal(declaration.yapp[0].method, "balance");
  server.reply(declaration);

  server.send(claim(ADA, 1, "ada-1"));
  const first = await server.next("update_yapp", (r) => r.payload.total === 1);
  assert.equal(first.payload.claims, 1);
  server.reply(first);

  // The same serial or claim id never counts twice.
  server.send(claim(ADA, 1, "ada-1"));
  // A cooldown blocks a second claim from the same account.
  server.send(claim(ADA, 2, "ada-2"));
  server.send(claim(EMRE, 3, "emre-1"));
  const second = await server.next("update_yapp", (r) => r.payload.total === 2);
  assert.equal(second.payload.claims, 2);
  server.reply(second);

  server.send({
    v: 1, type: "event", event: "interaction", kind: "yapp_call",
    space: "s", channel: "c", thread: null, call_id: "1".repeat(32),
    sender: ADA, sender_device: "d".repeat(64), roles: [], message: "m1",
    instance: "i1", method: "balance", params: {},
  });
  const answer = await server.next("interaction_reply");
  assert.equal(answer.sender, ADA);
  assert.deepEqual(answer.result, { balance: 1 });
  server.reply(answer);
});
