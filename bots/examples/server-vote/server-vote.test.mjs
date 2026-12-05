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
const EMRE = "e".repeat(64);

class FakeServer {
  constructor({ kv = new Map(), env = {} } = {}) {
    this.kv = kv;
    this.updates = [];
    this.pending = [];
    this.waiters = [];
    this.stderr = "";
    this.closed = false;
    this.child = spawn(process.execPath, [script], {
      stdio: ["pipe", "pipe", "pipe"],
      windowsHide: true,
      env: { ...process.env, VOTE_CLOSE_MS: "80", VOTE_BATCH_MS: "20", ...env },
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
      case "send_yapp": this.reply(request, { instance: "i1", message_id: "m1", self_addr: "s".repeat(32) }); return;
      case "send_message": this.reply(request, { message_id: "card1" }); return;
      case "send_poll": this.reply(request, { poll: "poll1", message_id: "m2" }); return;
      case "kv_get": this.reply(request, { value: this.kv.get(request.key) ?? null }); return;
      case "kv_set": this.kv.set(request.key, JSON.parse(JSON.stringify(request.value))); this.reply(request); return;
      case "kv_list": {
        const keys = [...this.kv.keys()].filter((key) => key.startsWith(request.prefix ?? "")).sort();
        const after = request.after;
        const start = after ? keys.findIndex((key) => key > after) : 0;
        const page = keys.slice(start < 0 ? keys.length : start, (start < 0 ? keys.length : start) + (request.limit ?? 100));
        const next = page.length === (request.limit ?? 100) ? page[page.length - 1] : null;
        this.reply(request, { keys: page, next });
        return;
      }
      case "update_yapp": case "declare_host": case "register_commands": this.reply(request); return;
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
  async expectNone(type, match = () => true, timeout = 300) {
    try {
      const request = await this.next(type, match, timeout);
      throw new Error(`unexpected ${type}: ${JSON.stringify(request)}`);
    } catch (error) {
      if (error.message.startsWith("unexpected")) throw error;
    }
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

function hello() { return { v: 1, type: "hello", bot: "server-vote", account: BOT, spaces: [] }; }
function command(options) {
  return {
    v: 1, type: "event", event: "command", space: "s", channel: "c", thread: null,
    name: "vote", args: "", options,
    message: { id: "cmd", author: { account: ADA, name: "Ada", bot: false }, text: "/vote", reply_to: null, attachments: [], created_at_ms: 0 },
  };
}
function ballot(sender, option, id = "1".repeat(32)) {
  return {
    v: 1, type: "event", event: "interaction", kind: "yapp_call",
    space: "s", channel: "c", thread: null, call_id: id,
    sender, sender_device: "d".repeat(64), sender_addr: "p".repeat(32), roles: [],
    message: "m1", instance: "i1", method: "vote", params: { option },
  };
}

async function startPoll(server, duration = 0) {
  server.send(hello());
  server.reply(await server.next("register_commands"));
  server.send(command({ question: "Lunch? | Pizza | Salad", duration_s: duration }));
  server.reply(await server.next("send_yapp"));
  const initial = await server.next("update_yapp", (r) => r.payload.kind === "poll");
  server.reply(initial);
}

test("secret ballots count, change and close; a late ballot is refused", async (t) => {
  const server = new FakeServer();
  t.after(() => server.close());
  await startPoll(server);

  server.send(ballot(ADA, "o0"));
  const first = await server.next("interaction_reply");
  assert.deepEqual(first.result, { option: "o0" });
  server.reply(first);
  let state = await server.next("update_yapp", (r) => r.payload.counts?.o0 === 1);
  assert.equal(state.payload.total, 1);
  server.reply(state);

  // A member may change the one ballot before the close.
  server.send(ballot(ADA, "o1", "2".repeat(32)));
  const changed = await server.next("interaction_reply", (r) => r.call_id === "2".repeat(32));
  assert.deepEqual(changed.result, { option: "o1" });
  server.reply(changed);
  state = await server.next("update_yapp", (r) => r.payload.counts?.o1 === 1);
  assert.equal(state.payload.counts.o0, 0);
  assert.equal(state.payload.total, 1);
  server.reply(state);

  const card = await server.next("send_message", (r) => Boolean(r.components), 5000);
  assert.match(card.text, /Pizza: 0/);
  assert.match(card.text, /Salad: 1/);
  server.reply(card, { message_id: "card1" });

  server.send(ballot(EMRE, "o0", "3".repeat(32)));
  const late = await server.next("interaction_reply", (r) => r.call_id === "3".repeat(32));
  assert.equal(late.error, "forbidden");
  server.reply(late);
  await server.expectNone("update_yapp", (r) => r.payload.counts?.o0 === 1 && r.payload.total > 1);
  const published = JSON.stringify(server.updates.map((update) => update.payload));
  for (const account of [ADA, EMRE]) {
    assert.equal(published.includes(account), false, "no raw account id");
    assert.equal(published.includes(account.slice(0, 8)), false, "no account prefix");
  }
});

test("votes batch their count updates while the poll is open", async (t) => {
  const server = new FakeServer({ env: { VOTE_BATCH_MS: "1000", VOTE_CLOSE_MS: "30000" } });
  t.after(() => server.close());
  await startPoll(server, 30);
  for (let index = 0; index < 5; index += 1) {
    const sender = index.toString(16).padStart(64, "0");
    server.send(ballot(sender, index % 2 === 0 ? "o0" : "o1", `${index + 1}`.repeat(32)));
    const answer = await server.next("interaction_reply", (r) => r.sender === sender);
    server.reply(answer);
  }
  await new Promise((resolve) => setTimeout(resolve, 1500));
  const published = server.updates.filter(
    (request) => request.payload.kind === "poll" && (request.payload.total ?? 0) > 0
  );
  assert.equal(published.length, 1);
  assert.equal(published[0].payload.total, 5);
});

test("a close never lets a racing vote republish an open card", async (t) => {
  const server = new FakeServer({ env: { VOTE_CLOSE_MS: "300", VOTE_BATCH_MS: "10" } });
  t.after(() => server.close());
  await startPoll(server);
  await new Promise((resolve) => setTimeout(resolve, 280));
  server.send(ballot(EMRE, "o0", "9".repeat(32)));
  const card = await server.next("send_message", (r) => Boolean(r.components), 5000);
  server.reply(card, { message_id: "card1" });
  await new Promise((resolve) => setTimeout(resolve, 100));
  const states = server.updates.filter((request) => request.payload.kind === "poll");
  const closedAt = states.findIndex((request) => request.payload.closed === true);
  assert.ok(closedAt >= 0, "a closed publish exists");
  assert.equal(
    states.slice(closedAt + 1).some((request) => request.payload.closed === false),
    false,
    "nothing reopened the card"
  );
});

test("a restarted bot resumes the poll and keeps its ballots", async (t) => {
  const kv = new Map();
  const first = new FakeServer({ kv });
  await startPoll(first, 30);
  first.send(ballot(ADA, "o0", "4".repeat(32)));
  const voted = await first.next("interaction_reply", (r) => r.call_id === "4".repeat(32));
  assert.deepEqual(voted.result, { option: "o0" });
  first.reply(voted);
  await first.next("update_yapp", (r) => r.payload.counts?.o0 === 1);
  await first.close();

  const second = new FakeServer({ kv });
  t.after(() => second.close());
  second.send(hello());
  second.reply(await second.next("register_commands"));
  const declaration = await second.next("declare_host", (r) =>
    r.yapp?.some((entry) => entry.method === "vote"));
  second.reply(declaration);
  second.send(ballot(EMRE, "o1", "5".repeat(32)));
  const resumed = await second.next("interaction_reply", (r) => r.call_id === "5".repeat(32));
  assert.deepEqual(resumed.result, { option: "o1" });
  second.reply(resumed);
  const state = await second.next("update_yapp", (r) => r.payload.counts?.o1 === 1);
  assert.equal(state.payload.counts.o0, 1);
  assert.equal(state.payload.total, 2);
});

test("BM-9: a refused voter write does not count the ballot twice", async (t) => {
  const server = new FakeServer({ env: { VOTE_BATCH_MS: "1", VOTE_CLOSE_MS: "30000" } });
  t.after(() => server.close());
  let refuse = true;
  const answer = server._answer.bind(server);
  server._answer = (request) => {
    if (refuse && request.type === "kv_set" && request.key.includes(":v:")) {
      refuse = false;
      server.send({ v: 1, type: "reply", id: request.id, ok: false, error: "rate_limited",
        message: "over 50 commands a second" });
      return;
    }
    answer(request);
  };
  await startPoll(server, 30);
  server.send(ballot(ADA, "o0", "1".repeat(32)));
  await new Promise((resolve) => setTimeout(resolve, 150));
  server.send(ballot(ADA, "o0", "2".repeat(32)));
  await server.next("interaction_reply", (r) => r.call_id === "2".repeat(32));
  await new Promise((resolve) => setTimeout(resolve, 150));
  const stored = server.kv.get("vote:i1");
  assert.equal(stored.total, 1, "one member, one ballot");
  assert.equal(stored.counts.o0, 1);
});
