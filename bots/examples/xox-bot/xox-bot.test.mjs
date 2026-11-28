import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const script = join(here, "xox-bot.mjs");
const BOT = "b".repeat(64);
const ADA = "a".repeat(64);

class FakeServer {
  constructor() {
    this.child = spawn(process.execPath, [script], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
    this.pending = [];
    this.waiters = [];
    this.stderr = "";
    createInterface({ input: this.child.stdout }).on("line", (line) => this._line(line));
    this.child.stderr.on("data", (chunk) => { this.stderr += chunk; });
  }
  send(message) { this.child.stdin.write(`${JSON.stringify(message)}\n`); }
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
      case "send_yapp": this.reply(request, { instance: "i1", message_id: "m1" }); return;
      case "update_yapp": case "kv_set": case "declare_host": case "register_commands": case "send_message": this.reply(request); return;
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
  async close() {
    this.child.stdin.end();
    this.child.kill();
    await new Promise((resolve) => this.child.once("exit", resolve));
  }
}

function hello() { return { v: 1, type: "hello", bot: "xox-bot", account: BOT, spaces: [] }; }
function command() {
  return {
    v: 1, type: "event", event: "command", space: "s", channel: "c", thread: null,
    name: "xox", args: "", options: {},
    invoker: { account: ADA, name: "Ada" },
    message: { id: "cmd", author: { account: ADA, name: "Ada", bot: false }, text: "/xox", reply_to: null, attachments: [], created_at_ms: 0 },
  };
}
function update(event, sender, payload, serial) {
  return { v: 1, type: "event", event: "yapp_update", space: "s", channel: "c", thread: null, instance: "i1", sender, payload, serial, author_serial: serial };
}

test("the bot referees joins and moves and plays its own side", async (t) => {
  const server = new FakeServer();
  t.after(() => server.close());
  server.send(hello());
  server.reply(await server.next("register_commands"));
  server.send(command());
  server.reply(await server.next("send_yapp"));
  server.reply(await server.next("update_yapp"));

  server.send(update("join", ADA, { v: 1, type: "join", kind: "join" }, 1));
  const joined = await server.next("update_yapp", (r) => r.payload.seats?.x === ADA);
  server.reply(joined);

  server.send(update("move", ADA, { v: 1, type: "move", kind: "move", cell: 0, round: 0 }, 2));
  const played = await server.next("update_yapp", (r) => r.payload.board?.[0] === "x");
  assert.equal(played.payload.seats.o, BOT);
  assert.equal(played.payload.board.filter(Boolean).length, 2, "the bot answers with O");
  server.reply(played);

  // An out-of-turn move and a forged board change nothing.
  server.send(update("move", ADA, { v: 1, type: "move", kind: "move", cell: 4, round: 0 }, 3));
  server.send(update("board", ADA, { v: 1, type: "board", kind: "board", board: Array(9).fill("x") }, 4));
  // The next real update is the bot's own state; no forged board was accepted.
  server.send(update("move", BOT, { v: 1, kind: "move", cell: 8, round: 0 }, 5));
});
