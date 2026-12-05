import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const script = join(here, "giveaway.mjs");

const BOT = "0".repeat(64);
const ALICE = "a".repeat(64);
const BOB = "b".repeat(64);
const CARA = "c".repeat(64);

class FakeServer {
  constructor({ kv = new Map(), members = [], env = {} } = {}) {
    this.kv = kv;
    this.members = members;
    this.messageSeq = 1;
    this.pending = [];
    this.waiters = [];
    this.failures = [];
    this.stderr = "";
    this.closed = false;

    this.child = spawn(process.execPath, [script], {
      stdio: ["pipe", "pipe", "pipe"],
      windowsHide: true,
      env: { ...process.env, GIVEAWAY_RETRY_MS: "5", ...env },
    });

    createInterface({ input: this.child.stdout }).on("line", (line) => {
      this._handleLine(line);
    });
    this.child.stderr.on("data", (chunk) => {
      this.stderr += chunk.toString();
    });
    this.child.on("exit", (code, signal) => {
      this.closed = true;
      const reason = `bot exited (${code ?? signal}) before a line; stderr:\n${this.stderr}`;
      for (const waiter of this.waiters.splice(0)) {
        clearTimeout(waiter.timer);
        waiter.reject(new Error(reason));
      }
    });
  }

  send(message) {
    if (this.closed) return;
    this.child.stdin.write(`${JSON.stringify(message)}\n`);
  }

  reply(request, result = {}) {
    this.send({ v: 1, type: "reply", id: request.id, ok: true, result });
  }

  fail(request, code, message = code) {
    this.send({ v: 1, type: "reply", id: request.id, ok: false, error: code, message });
  }

  failOnce(type, code, predicate = () => true) {
    this.failures.push({ type, code, predicate });
  }

  _handleLine(line) {
    let request;
    try {
      request = JSON.parse(line);
    } catch {
      return;
    }
    if (!request || request.type === "pong") return;

    const failure = this.failures.findIndex(
      (item) => item.type === request.type && item.predicate(request)
    );
    if (failure >= 0) {
      const [{ code }] = this.failures.splice(failure, 1);
      this.fail(request, code);
      this._offer(request);
      return;
    }

    this._defaultReply(request);
    this._offer(request);
  }

  _defaultReply(request) {
    switch (request.type) {
      case "register_commands":
      case "react":
      case "edit_message":
      case "delete_message":
        this.reply(request);
        return;
      case "send_message":
        this.reply(request, { message_id: `msg-${this.messageSeq++}` });
        return;
      case "list_members":
        this.reply(request, { members: this.members, next: null });
        return;
      case "kv_get":
        this.reply(request, {
          value: this.kv.has(request.key) ? this.kv.get(request.key) : null,
        });
        return;
      case "kv_set":
        this.kv.set(request.key, JSON.parse(JSON.stringify(request.value)));
        this.reply(request);
        return;
      case "kv_delete":
        this.kv.delete(request.key);
        this.reply(request);
        return;
      default:
        this.reply(request);
    }
  }

  _offer(request) {
    for (let index = 0; index < this.waiters.length; index += 1) {
      const waiter = this.waiters[index];
      if (waiter.type !== request.type || !waiter.predicate(request)) continue;
      this.waiters.splice(index, 1);
      clearTimeout(waiter.timer);
      waiter.resolve(request);
      return;
    }
    this.pending.push(request);
  }

  next(type, predicate = () => true, timeoutMs = 5000) {
    const index = this.pending.findIndex(
      (request) => request.type === type && predicate(request)
    );
    if (index >= 0) return Promise.resolve(this.pending.splice(index, 1)[0]);

    return new Promise((resolve, reject) => {
      const waiter = {
        type,
        predicate,
        timer: null,
        resolve: (request) => {
          clearTimeout(waiter.timer);
          resolve(request);
        },
        reject: (error) => {
          clearTimeout(waiter.timer);
          reject(error);
        },
      };
      waiter.timer = setTimeout(() => {
        const at = this.waiters.indexOf(waiter);
        if (at >= 0) this.waiters.splice(at, 1);
        reject(
          new Error(
            `timed out waiting for ${type}; stderr:\n${this.stderr}\npending: ${this.pending
              .map((item) => item.type)
              .join(", ")}`
          )
        );
      }, timeoutMs);
      this.waiters.push(waiter);
    });
  }

  async expectNone(type, predicate = () => true, timeoutMs = 250) {
    const existing = this.pending.find(
      (request) => request.type === type && predicate(request)
    );
    if (existing) throw new Error(`unexpected ${type}: ${JSON.stringify(existing)}`);

    try {
      const request = await this.next(type, predicate, timeoutMs);
      throw new Error(`unexpected ${type}: ${JSON.stringify(request)}`);
    } catch (error) {
      if (error.message.startsWith("unexpected")) throw error;
      if (!error.message.startsWith("timed out")) throw error;
    }
  }

  async close() {
    if (this.closed) return;
    this.closed = true;
    this.child.stdin.end();
    this.child.kill();
    await new Promise((resolve) => {
      if (this.closed) return resolve();
      const timer = setTimeout(resolve, 1000);
      this.child.once("exit", () => {
        clearTimeout(timer);
        resolve();
      });
    });
  }
}

function message(id, author) {
  return {
    id,
    author: { account: author, name: author === ALICE ? "Ada" : "Member", bot: false },
    text: "/giveaway",
    reply_to: null,
    attachments: [],
    created_at_ms: 0,
  };
}

function command(action, options = {}, invoker = ALICE, id = `cmd-${Math.random()}`) {
  return {
    v: 1,
    type: "event",
    event: "command",
    space: "space-1",
    channel: "channel-1",
    thread: null,
    name: "giveaway",
    args: "",
    options: { action, ...options },
    invoker: {
      account: invoker,
      name: invoker === ALICE ? "Ada" : "Member",
    },
    message: message(id, invoker),
  };
}

function reaction(event, messageId, account, emoji = "🎉") {
  return {
    v: 1,
    type: "event",
    event,
    space: "space-1",
    channel: "channel-1",
    thread: null,
    message_id: messageId,
    emoji,
    account,
  };
}

async function handshake(server) {
  server.send({
    v: 1,
    type: "hello",
    bot: "giveaway",
    account: BOT,
    spaces: [{ id: "space-1", name: "Test Space" }],
  });
  await server.next("register_commands");
  await server.next("kv_get", (request) => request.key === "giveaway:index");
  await server.next("kv_set", (request) => request.key === "giveaway:index");
}

async function start(server, { duration = "10m", winners = 1 } = {}) {
  server.send(
    command("start", { prize: "Movie night", duration, winners }, ALICE, "cmd-start")
  );
  const announcement = await server.next(
    "send_message",
    (request) => !request.ephemeral
  );
  assert.match(announcement.text, /Movie night/);
  assert.match(announcement.text, /React with 🎉/);

  const id = /ID: ([0-9a-f]+)/.exec(announcement.text)[1];
  await server.next("react", (request) => request.emoji === "🎉");
  await server.next(
    "kv_set",
    (request) => request.key === `giveaway:${id}`
  );
  await server.next(
    "kv_set",
    (request) =>
      request.key === "giveaway:index" &&
      request.value.items.some((item) => item.id === id)
  );
  await server.next("send_message", (request) => request.ephemeral === true);

  return { id, messageId: `msg-${server.messageSeq - 2}` };
}

async function enter(server, id, messageId, account) {
  server.send(reaction("reaction_added", messageId, account));
  await server.next(
    "kv_set",
    (request) =>
      request.key.startsWith(`giveaway:${id}:entrants:`) &&
      request.value.includes(account)
  );
  await server.next(
    "kv_set",
    (request) =>
      request.key === "giveaway:index" &&
      request.value.items.some(
        (item) => item.id === id && item.entries > 0
      )
  );
}

async function end(server, id) {
  server.send(command("end", { id }, ALICE, "cmd-end"));
  const result = await server.next(
    "send_message",
    (request) => request.reply_to && !request.ephemeral
  );
  await server.next(
    "edit_message",
    (request) => request.message_id && request.text.includes("ended")
  );
  await server.next(
    "kv_set",
    (request) =>
      request.key === `giveaway:${id}` && request.value.status === "ended"
  );
  return result;
}

test("start posts an announcement, reacts, stores state and confirms", async (t) => {
  const server = new FakeServer();
  t.after(() => server.close());
  await handshake(server);

  const { id } = await start(server);
  const state = server.kv.get(`giveaway:${id}`);
  assert.equal(state.status, "active");
  assert.equal(state.creator, ALICE);
  assert.equal(state.prize, "Movie night");
  assert.equal(state.winners, 1);
});

test("reactions add and remove unique entrants", async (t) => {
  const server = new FakeServer();
  t.after(() => server.close());
  await handshake(server);
  const { id, messageId } = await start(server);

  await enter(server, id, messageId, BOB);
  const page = server.kv.get(`giveaway:${id}:entrants:0`);
  assert.deepEqual(page, [BOB]);

  server.send(reaction("reaction_added", messageId, BOB));
  await server.expectNone(
    "kv_set",
    (request) => request.key.startsWith(`giveaway:${id}:entrants:`)
  );

  server.send(reaction("reaction_removed", messageId, BOB));
  await server.next(
    "kv_set",
    (request) =>
      request.key === `giveaway:${id}:entrants:0` &&
      request.value.length === 0
  );
  await server.next(
    "kv_set",
    (request) =>
      request.key === `giveaway:${id}` && request.value.entrant_count === 0
  );
});

test("ending replies with mentions and edits the announcement", async (t) => {
  const server = new FakeServer({
    members: [
      { account: BOB, name: "Bob" },
      { account: CARA, name: "Cara" },
    ],
  });
  t.after(() => server.close());
  await handshake(server);
  const { id, messageId } = await start(server);

  await enter(server, id, messageId, BOB);
  await enter(server, id, messageId, CARA);

  const result = await end(server, id);
  assert.match(result.text, /Winner/);
  assert.match(result.text, /Entries: 2/);
  assert.match(result.text, /@(Bob|Cara)/);

  const state = server.kv.get(`giveaway:${id}`);
  assert.equal(state.status, "ended");
  assert.equal(state.winners_list.length, 1);
});

test("reroll picks a new winner from the remaining entrants", async (t) => {
  const server = new FakeServer({
    members: [
      { account: BOB, name: "Bob" },
      { account: CARA, name: "Cara" },
    ],
  });
  t.after(() => server.close());
  await handshake(server);
  const { id, messageId } = await start(server);

  await enter(server, id, messageId, BOB);
  await enter(server, id, messageId, CARA);
  await end(server, id);

  const before = server.kv.get(`giveaway:${id}`).winners_list[0];
  server.send(command("reroll", { id }, ALICE, "cmd-reroll"));
  const result = await server.next(
    "send_message",
    (request) => request.reply_to && request.text.includes("rerolled")
  );
  await server.next(
    "kv_set",
    (request) =>
      request.key === `giveaway:${id}` &&
      request.value.winners_list[0] !== before
  );

  assert.match(result.text, new RegExp(`@${before === BOB ? "Cara" : "Bob"}`));
});

test("a restarted bot resumes the timer and entrants from kv", async (t) => {
  const first = new FakeServer({
    members: [
      { account: BOB, name: "Bob" },
      { account: CARA, name: "Cara" },
    ],
  });
  t.after(() => first.close());
  await handshake(first);
  const { id, messageId } = await start(first, { duration: "2s" });
  await enter(first, id, messageId, BOB);
  await first.close();

  const second = new FakeServer({
    kv: new Map(first.kv),
    members: first.members,
  });
  t.after(() => second.close());
  await handshake(second);
  const page = await second.next("kv_get", (request) =>
    request.key.startsWith(`giveaway:${id}:entrants:`)
  );
  assert.equal(page.key, `giveaway:${id}:entrants:0`);

  const result = await second.next(
    "send_message",
    (request) => request.reply_to && !request.ephemeral,
    5000
  );
  assert.match(result.text, /Bob/);
  await second.next(
    "kv_set",
    (request) =>
      request.key === `giveaway:${id}` && request.value.status === "ended"
  );
});

test("a near-full kv index of active giveaways refuses a new giveaway with a clear reply", async (t) => {
  const kv = new Map([
    [
      "giveaway:index",
      {
        v: 1,
        items: [
          {
            id: "old",
            space: "space-1",
            status: "active",
            entries: 0,
            pages: 0,
            bytes: 900 * 1024,
            ended_at_ms: 1,
          },
        ],
        total_bytes: 900 * 1024,
      },
    ],
    [
      "giveaway:old",
      {
        v: 1,
        id: "old",
        space: "space-1",
        channel: "c",
        message_id: "m",
        prize: "x",
        winners: 1,
        status: "active",
        ends_at_ms: Date.now() + 3_600_000,
        creator: "a",
      },
    ],
  ]);
  const server = new FakeServer({ kv });
  t.after(() => server.close());
  await handshake(server);

  server.send(command("start", { prize: "Pizza", duration: "10m", winners: 1 }));
  const reply = await server.next("send_message", (request) => request.ephemeral);
  assert.match(reply.text, /storage is almost full/);
  await server.expectNone("send_message", (request) => !request.ephemeral);
});

test("a kv quota error is surfaced to the invoker as an ephemeral reply", async (t) => {
  const server = new FakeServer();
  t.after(() => server.close());
  await handshake(server);
  server.failOnce("kv_set", "quota", (request) => request.key.startsWith("giveaway:"));

  server.send(command("start", { prize: "Pizza", duration: "10m", winners: 1 }));
  await server.next("send_message", (request) => !request.ephemeral);
  const reply = await server.next(
    "send_message",
    (request) => request.ephemeral && /quota is full/.test(request.text)
  );
  assert.match(reply.text, /quota is full/);
});

test("only the creator can end a giveaway", async (t) => {
  const server = new FakeServer();
  t.after(() => server.close());
  await handshake(server);
  const { id } = await start(server);

  server.send(command("end", { id }, BOB, "cmd-end-other"));
  const reply = await server.next("send_message", (request) => request.ephemeral);
  assert.match(reply.text, /Only the member who started/);
  await server.expectNone("list_members");
});

test("a rate-limited announcement is retried", async (t) => {
  const server = new FakeServer({ env: { GIVEAWAY_RETRY_MS: "5" } });
  t.after(() => server.close());
  await handshake(server);
  server.failOnce(
    "send_message",
    "rate_limited",
    (request) => !request.ephemeral
  );

  server.send(
    command("start", { prize: "Movie night", duration: "10m", winners: 1 })
  );
  const first = await server.next("send_message", (request) => !request.ephemeral);
  const second = await server.next("send_message", (request) => !request.ephemeral);
  assert.equal(first.text, second.text);
});

test("BM-8: ended giveaways are forgotten to make room, never a reason to refuse", async (t) => {
  const kv = new Map([
    [
      "giveaway:index",
      {
        v: 1,
        items: [
          {
            id: "old",
            space: "space-1",
            status: "ended",
            entries: 0,
            pages: 0,
            bytes: 900 * 1024,
            ended_at_ms: 1,
          },
        ],
        total_bytes: 900 * 1024,
      },
    ],
    ["giveaway:old", { v: 1, id: "old", status: "ended" }],
  ]);
  const server = new FakeServer({ kv });
  t.after(() => server.close());
  await handshake(server);

  server.send(command("start", { prize: "Pizza", duration: "10m", winners: 1 }));
  const announcement = await server.next("send_message", (request) => !request.ephemeral);
  assert.match(announcement.text, /Pizza/);
  assert.equal(kv.has("giveaway:old"), false, "the ended giveaway's state is deleted");
});
