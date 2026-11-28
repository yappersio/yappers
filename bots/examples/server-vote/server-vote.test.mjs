import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const script = join(here, "server-vote.mjs");
const BOT = "b".repeat(64);
const ADA = "a".repeat(64);

class FakeServer {
  constructor() {
    this.child = spawn(process.execPath, [script], {
      stdio: ["pipe", "pipe", "pipe"],
      windowsHide: true,
      env: { ...process.env, VOTE_CLOSE_MS: "80" },
    });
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
      case "send_message": this.reply(request, { message_id: "card1" }); return;
      case "send_poll": this.reply(request, { poll: "poll1", message_id: "m2" }); return;
      case "update_yapp": case "kv_set": case "declare_host": case "register_commands": this.reply(request); return;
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

function hello() { return { v: 1, type: "hello", bot: "server-vote", account: BOT, spaces: [] }; }
function command(options) {
  return {
    v: 1, type: "event", event: "command", space: "s", channel: "c", thread: null,
    name: "vote", args: "", options,
    message: { id: "cmd", author: { account: ADA, name: "Ada", bot: false }, text: "/vote", reply_to: null, attachments: [], created_at_ms: 0 },
  };
}
function update(sender, payload, serial) {
  return { v: 1, type: "event", event: "yapp_update", space: "s", channel: "c", thread: null, instance: "i1", sender, payload, serial, author_serial: serial };
}

test("the bot posts the poll, tallies one vote each and closes with a button", async (t) => {
  const server = new FakeServer();
  t.after(() => server.close());
  server.send(hello());
  server.reply(await server.next("register_commands"));
  server.send(command({ question: "Lunch? | Pizza | Salad", duration_s: 1 }));
  const sent = await server.next("send_yapp");
  assert.equal(sent.yapp, "package:poll.xdc");
  server.reply(sent, { instance: "i1", message_id: "m1" });

  const initial = await server.next("update_yapp", (r) => r.payload.kind === "poll");
  server.reply(initial);

  server.send(update(ADA, { v: 1, type: "vote", kind: "vote", option: "o0" }, 1));
  const voted = await server.next("update_yapp", (r) => r.payload.counts?.o0 === 1);
  assert.equal(voted.payload.total, 1);
  server.reply(voted);

  // A second vote from the same account is ignored.
  server.send(update(ADA, { v: 1, type: "vote", kind: "vote", option: "o1" }, 2));

  const card = await server.next("send_message", (r) => Boolean(r.components), 5000);
  assert.match(card.text, /Lunch\?/);
  assert.match(card.text, /Pizza: 1/);
  assert.match(card.text, /Salad: 0/);
  assert.equal(card.components[0].buttons[0].custom_id, "vote:details:i1");
  server.reply(card, { message_id: "card1" });

  server.send({
    v: 1, type: "event", event: "interaction", kind: "component",
    space: "s", channel: "c", thread: null, call_id: "1".repeat(32),
    sender: ADA, sender_device: "d".repeat(64), roles: [], message: "card1",
    custom_id: "vote:details:i1", values: [],
  });
  const answer = await server.next("interaction_reply");
  assert.match(answer.ephemeral.text, /Pizza: 1/);
  server.reply(answer);
});
