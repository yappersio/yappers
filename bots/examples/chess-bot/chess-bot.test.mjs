import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const script = join(here, "chess-bot.mjs");
const BOT = "b".repeat(64);
const ADA = "a".repeat(64);
const ADA_ADDR = "1".repeat(32);
const SELF_ADDR = "5".repeat(32);

class FakeServer {
  constructor({ kv = new Map(), holdFirstUpdate = false } = {}) {
    this.kv = kv;
    // Holds the reply to the first board, so a test can deliver a join first.
    this.holdFirstUpdate = holdFirstUpdate;
    this.held = null;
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
  send(message) { if (!this.closed && !this.child.stdin.writableEnded) this.child.stdin.write(`${JSON.stringify(message)}\n`); }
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
        this.reply(request, { instance: "i1", message_id: "m1", self_addr: SELF_ADDR });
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
      case "update_yapp":
        if (this.holdFirstUpdate && !this.held) {
          this.held = request;
          return;
        }
        this.reply(request);
        return;
      case "declare_host": case "register_commands": case "send_message":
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

function hello() { return { v: 1, type: "hello", bot: "chess-bot", account: BOT, spaces: [] }; }
function command() {
  return {
    v: 1, type: "event", event: "command", space: "s", channel: "c", thread: null,
    name: "chess", args: "", options: {},
    invoker: { account: ADA, name: "Ada" },
    message: { id: "cmd", author: { account: ADA, name: "Ada", bot: false }, text: "/chess", reply_to: null, attachments: [], created_at_ms: 0 },
  };
}
function update(sender, senderAddr, payload, serial) {
  return {
    v: 1, type: "event", event: "yapp_update", space: "s", channel: "c", thread: null,
    instance: "i1", sender, sender_addr: senderAddr, payload, serial, author_serial: serial,
  };
}
async function until(check, timeout = 5000) {
  const deadline = Date.now() + timeout;
  for (;;) {
    const value = check();
    if (value) return value;
    if (Date.now() >= deadline) throw new Error("condition timed out");
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}
const EMRE = "e".repeat(64);
const EMRE_ADDR = "2".repeat(32);

async function startGame(server) {
  server.send(hello());
  server.reply(await server.next("register_commands"));
  server.send(command());
  server.reply(await server.next("send_yapp"));
  await server.next("update_yapp", (r) => r.payload.seats?.b === SELF_ADDR);
}

const request = (type, fields = {}) => ({ v: 1, type, kind: type, ...fields });

test("seats are the page's keyed addresses; the bot answers as Black; no account id is published", async (t) => {
  const server = new FakeServer();
  t.after(() => server.close());
  await startGame(server);

  server.send(update(ADA, ADA_ADDR, request("join", { color: "w" }), 1));
  const joined = await server.next("update_yapp", (r) => r.payload.seats?.w === ADA_ADDR);
  assert.equal(joined.payload.seats.b, SELF_ADDR);
  assert.deepEqual(joined.payload.moves, []);

  server.send(update(ADA, ADA_ADDR, request("move", { uci: "e2e4", round: 0, ply: 0 }), 2));
  const played = await until(() => server.updates.find((r) => r.payload.moves?.[0] === "e2e4"));
  assert.equal(played.payload.moves.length, 2, "the bot answers as Black");

  const published = JSON.stringify(server.updates.map((r) => r.payload));
  assert.equal(published.includes(ADA), false);
  assert.equal(published.includes(SELF_ADDR), true);
});

test("illegal, out-of-turn, stale and spectator moves are ignored", async (t) => {
  const server = new FakeServer();
  t.after(() => server.close());
  await startGame(server);
  server.send(update(ADA, ADA_ADDR, request("join", { color: "w" }), 1));
  await server.next("update_yapp", (r) => r.payload.seats?.w === ADA_ADDR);
  server.send(update(ADA, ADA_ADDR, request("move", { uci: "e2e5", round: 0, ply: 0 }), 2));
  server.send(update(EMRE, EMRE_ADDR, request("move", { uci: "d2d4", round: 0, ply: 0 }), 1));
  server.send(update(ADA, ADA_ADDR, request("move", { uci: "d2d4", round: 1, ply: 0 }), 3));
  server.send(update(ADA, ADA_ADDR, request("move", { uci: "c2c4", round: 0, ply: 0 }), 4));
  const played = await until(() => server.updates.find((r) => r.payload.moves?.length >= 2));
  assert.equal(played.payload.moves[0], "c2c4");
  assert.equal(server.updates.filter((r) => r.payload.moves?.length === 1).length, 0);
});

test("resigning ends the game and a rematch swaps colours", async (t) => {
  const server = new FakeServer();
  t.after(() => server.close());
  await startGame(server);
  server.send(update(ADA, ADA_ADDR, request("join", { color: "w" }), 1));
  await server.next("update_yapp", (r) => r.payload.seats?.w === ADA_ADDR);
  server.send(update(ADA, ADA_ADDR, request("resign", { round: 0 }), 2));
  const over = await until(() => server.updates.find((r) => r.payload.result?.kind === "resign"));
  assert.deepEqual(over.payload.result, { kind: "resign", winner: "b" });
  server.send(update(ADA, ADA_ADDR, request("rematch", { round: 0 }), 3));
  const next = await until(() => server.updates.find((r) => r.payload.round === 1));
  assert.equal(next.payload.seats.w, SELF_ADDR);
  assert.equal(next.payload.seats.b, ADA_ADDR);
  assert.equal(next.payload.moves.length, 1, "the bot opens as White");
});

test("a restarted referee resumes the game", async (t) => {
  const kv = new Map();
  const first = new FakeServer({ kv });
  await startGame(first);
  first.send(update(ADA, ADA_ADDR, request("join", { color: "w" }), 1));
  await until(() => kv.get("chess:i1")?.seats?.w === ADA_ADDR);
  first.send(update(ADA, ADA_ADDR, request("move", { uci: "e2e4", round: 0, ply: 0 }), 2));
  await until(() => kv.get("chess:i1")?.moves?.length === 2);
  await first.close();

  const second = new FakeServer({ kv });
  t.after(() => second.close());
  second.send(hello());
  second.reply(await second.next("register_commands"));
  await new Promise((resolve) => setTimeout(resolve, 500));
  second.send(update(ADA, ADA_ADDR, request("move", { uci: "d2d4", round: 0, ply: 2 }), 3));
  await until(() => kv.get("chess:i1")?.moves?.length === 4);
  assert.equal(kv.get("chess:i1").moves[2], "d2d4");
});

test("a join that arrives before the first board is acknowledged is not dropped", async (t) => {
  const server = new FakeServer({ holdFirstUpdate: true });
  t.after(() => server.close());
  server.send(hello());
  server.reply(await server.next("register_commands"));
  server.send(command());
  server.reply(await server.next("send_yapp"));
  await server.next("update_yapp", (r) => r.payload.seats?.b === SELF_ADDR);
  server.send(update(ADA, ADA_ADDR, request("join", { color: "w" }), 1));
  await new Promise((resolve) => setTimeout(resolve, 100));
  server.reply(server.held);
  const joined = await server.next("update_yapp", (r) => r.payload.seats?.w === ADA_ADDR);
  assert.equal(joined.payload.seats.w, ADA_ADDR);
});
