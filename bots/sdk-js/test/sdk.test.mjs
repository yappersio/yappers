import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { MAX_LINE_BYTES } from "../yappers-bot.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const fixture = join(here, "..", "fixtures", "fixture.mjs");
const cronFixture = join(here, "..", "fixtures", "cron-fixture.mjs");

class FakeServer {
  constructor(script = fixture) {
    this.child = spawn(process.execPath, [script], {
      stdio: ["pipe", "pipe", "pipe"],
      windowsHide: true,
    });
    this.lines = [];
    this.waiters = [];
    this.stderr = "";
    this.closed = false;

    createInterface({ input: this.child.stdout }).on("line", (line) => {
      const waiter = this.waiters.shift();
      if (waiter) {
        clearTimeout(waiter.timer);
        waiter.resolve(line);
      } else {
        this.lines.push(line);
      }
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
    this.child.stdin.write(`${JSON.stringify(message)}\n`);
  }

  nextLine(timeoutMs = 5000) {
    if (this.lines.length > 0) return Promise.resolve(this.lines.shift());

    return new Promise((resolve, reject) => {
      const waiter = {
        timer: null,
        resolve: (line) => {
          clearTimeout(waiter.timer);
          resolve(line);
        },
        reject: (error) => {
          clearTimeout(waiter.timer);
          reject(error);
        },
      };
      waiter.timer = setTimeout(() => {
        const index = this.waiters.indexOf(waiter);
        if (index >= 0) this.waiters.splice(index, 1);
        reject(new Error(`timed out waiting for the bot; stderr:\n${this.stderr}`));
      }, timeoutMs);
      this.waiters.push(waiter);
    });
  }

  expectNoLine(timeoutMs = 250) {
    if (this.lines.length > 0) {
      return Promise.reject(
        new Error(`unexpected bot line: ${this.lines[0].slice(0, 300)}`)
      );
    }

    return new Promise((resolve, reject) => {
      const waiter = {
        timer: null,
        resolve: (line) => {
          clearTimeout(waiter.timer);
          reject(new Error(`unexpected bot line: ${line.slice(0, 300)}`));
        },
        reject: (error) => {
          clearTimeout(waiter.timer);
          reject(error);
        },
      };
      waiter.timer = setTimeout(() => {
        const index = this.waiters.indexOf(waiter);
        if (index >= 0) this.waiters.splice(index, 1);
        resolve();
      }, timeoutMs);
      this.waiters.push(waiter);
    });
  }

  async close() {
    if (this.closed) return;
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

function start(t, script = fixture) {
  const server = new FakeServer(script);
  t.after(async () => {
    await server.close();
  });
  return server;
}

async function nextJson(server) {
  const line = await server.nextLine();
  assert.ok(Buffer.byteLength(line, "utf8") <= MAX_LINE_BYTES);
  return JSON.parse(line);
}

async function handshake(server) {
  server.send({
    v: 1,
    type: "hello",
    bot: "testbot",
    account: "a".repeat(64),
    spaces: [{ id: "space-1", name: "Test Space" }],
    future_field: { ignored: true },
  });

  const request = await nextJson(server);
  assert.equal(request.v, 1);
  assert.equal(request.type, "set_profile");
  assert.equal(request.about, "hello:testbot:1");
  assert.equal(typeof request.id, "string");

  server.send({ v: 1, type: "reply", id: request.id, ok: true, result: {} });
  return request;
}

function message(text = "hello") {
  return {
    id: "message-1",
    author: { account: "b".repeat(64), name: "Ada", bot: false },
    text,
    reply_to: null,
    attachments: [],
    created_at_ms: 0,
  };
}

function messageEvent(text = "hello") {
  return {
    v: 1,
    type: "event",
    event: "message_created",
    space: "space-1",
    channel: "channel-1",
    thread: null,
    message: message(text),
    future_field: "ignored",
  };
}

function commandEvent(name, args = "") {
  return {
    v: 1,
    type: "event",
    event: "command",
    space: "space-1",
    channel: "channel-1",
    thread: null,
    name,
    args,
    message: message(`/${name} ${args}`.trim()),
  };
}

test("hello is stored and sent to the hello handler", async (t) => {
  const server = start(t);
  await handshake(server);
  assert.equal(server.lines.length, 0);
});

test("an event reaches its handler and an ok reply resolves the request", async (t) => {
  const server = start(t);
  await handshake(server);

  server.send(messageEvent("hi there"));

  const request = await nextJson(server);
  assert.equal(request.type, "send_message");
  assert.equal(request.space, "space-1");
  assert.equal(request.channel, "channel-1");
  assert.equal(request.text, "saw:hi there");

  server.send({
    v: 1,
    type: "reply",
    id: request.id,
    ok: true,
    result: { message_id: "sent-42" },
  });

  const followUp = await nextJson(server);
  assert.equal(followUp.type, "set_profile");
  assert.equal(followUp.about, "sent:sent-42");
});

test("an error reply rejects the request with its code", async (t) => {
  const server = start(t);
  await handshake(server);

  server.send(commandEvent("error"));

  const request = await nextJson(server);
  assert.equal(request.type, "send_message");
  assert.equal(request.text, "please fail");

  server.send({
    v: 1,
    type: "reply",
    id: request.id,
    ok: false,
    error: "rate_limited",
    message: "too many commands",
  });

  const followUp = await nextJson(server);
  assert.equal(followUp.type, "set_profile");
  assert.equal(followUp.about, "error:rate_limited");
});

test("bot.kv sends the kv requests and reads their results", async (t) => {
  const server = start(t);
  await handshake(server);

  server.send(commandEvent("kv"));

  const answer = (request, result) =>
    server.send({ v: 1, type: "reply", id: request.id, ok: true, result });

  const set = await nextJson(server);
  assert.equal(set.type, "kv_set");
  assert.equal(set.key, "score:ada");
  assert.deepEqual(set.value, { points: 3 });
  answer(set, {});

  const get = await nextJson(server);
  assert.equal(get.type, "kv_get");
  assert.equal(get.key, "score:ada");
  answer(get, { value: { points: 3 } });

  const list = await nextJson(server);
  assert.equal(list.type, "kv_list");
  assert.equal(list.prefix, "score:");
  assert.equal(list.limit, 10);
  assert.equal("after" in list, false);
  answer(list, { keys: ["score:ada"], next: null });

  const del = await nextJson(server);
  assert.equal(del.type, "kv_delete");
  assert.equal(del.key, "score:ada");
  answer(del, {});

  // A full store refuses with `quota`, which reaches the bot as the error code.
  const big = await nextJson(server);
  assert.equal(big.type, "kv_set");
  server.send({ v: 1, type: "reply", id: big.id, ok: false, error: "quota", message: "full" });

  const followUp = await nextJson(server);
  assert.equal(followUp.type, "set_profile");
  assert.equal(followUp.about, "kv-error:quota");
});

test("the bot exits when the server closes stdin, timers pending", async (t) => {
  const server = start(t);
  await handshake(server);
  const exited = new Promise((resolve) => server.child.once("exit", (code) => resolve(code)));
  server.child.stdin.end();
  const code = await Promise.race([
    exited,
    new Promise((_, reject) => setTimeout(() => reject(new Error("still running")), 5000)),
  ]);
  assert.equal(code, 0);
});

test("pings are answered with a pong", async (t) => {
  const server = start(t);
  await handshake(server);

  server.send({ v: 1, type: "ping", t: 12345 });

  const pong = await nextJson(server);
  assert.deepEqual(pong, { v: 1, type: "pong", t: 12345 });
});

test("unknown message types are ignored", async (t) => {
  const server = start(t);
  await handshake(server);

  server.send({ v: 1, type: "future_type", whatever: true });
  await server.expectNoLine();

  server.send({ v: 1, type: "ping", t: 7 });
  const pong = await nextJson(server);
  assert.equal(pong.type, "pong");
  assert.equal(pong.t, 7);
});

test("an output line past 256 KiB is refused", async (t) => {
  const server = start(t);
  await handshake(server);

  server.send(commandEvent("oversize"));

  const followUp = await nextJson(server);
  assert.equal(followUp.type, "set_profile");
  assert.equal(followUp.about, "oversize:line_too_large");
  await server.expectNoLine();
});

test("the Yapp, poll and subscription requests use their wire fields", async (t) => {
  const server = start(t);
  await handshake(server);

  server.send(commandEvent("yapps"));
  const answer = (request, result) =>
    server.send({ v: 1, type: "reply", id: request.id, ok: true, result });

  const yapp = await nextJson(server);
  assert.equal(yapp.type, "send_yapp");
  assert.equal(yapp.space, "space-1");
  assert.equal(yapp.channel, "channel-1");
  assert.equal(yapp.yapp, "catalog-1");
  assert.equal(yapp.title, "Checklist");
  answer(yapp, { instance: "instance-1" });

  const update = await nextJson(server);
  assert.equal(update.type, "update_yapp");
  assert.equal(update.instance, "a".repeat(64));
  assert.deepEqual(update.payload, { type: "move", x: 1 });
  answer(update, {});

  const poll = await nextJson(server);
  assert.equal(poll.type, "send_poll");
  assert.deepEqual(poll.options, ["Pizza", "Salad"]);
  assert.equal(poll.duration_s, 60);
  assert.equal(poll.multi, true);
  answer(poll, { poll: "poll-1", message_id: "create-1" });

  const filter = await nextJson(server);
  assert.equal(filter.type, "subscribe");
  assert.deepEqual(filter.channels, ["c".repeat(64)]);
  assert.deepEqual(filter.events, ["message_created"]);
  answer(filter, { channels: 1, events: 1 });

  const followUp = await nextJson(server);
  assert.equal(followUp.type, "set_profile");
  assert.equal(followUp.about, "yapps:instance-1:poll-1:1");
});

test("bot.yapp dispatches on payload.type for its instance", async (t) => {
  const server = start(t);
  await handshake(server);

  server.send({
    v: 1,
    type: "event",
    event: "yapp_update",
    space: "space-1",
    channel: "channel-1",
    thread: null,
    instance: "app-1",
    sender: "b".repeat(64),
    payload: { type: "move", x: 7 },
    serial: 3,
  });

  const reply = await nextJson(server);
  assert.equal(reply.type, "set_profile");
  assert.equal(reply.about, "yapp:7:3");

  // Another instance never sees app-1's handler.
  server.send({
    v: 1,
    type: "event",
    event: "yapp_update",
    space: "space-1",
    channel: "channel-1",
    thread: null,
    instance: "app-2",
    sender: "b".repeat(64),
    payload: { type: "other", x: 9 },
    serial: 1,
  });
  await server.expectNoLine();
});

test("a Yapp payload with prototype keys or excess depth is ignored", async (t) => {
  const server = start(t);
  await handshake(server);

  const unsafe = JSON.parse(
    '{"type":"move","x":5,"__proto__":{"polluted":true}}'
  );
  server.send({
    v: 1,
    type: "event",
    event: "yapp_update",
    space: "space-1",
    channel: "channel-1",
    thread: null,
    instance: "app-2",
    sender: "b".repeat(64),
    payload: unsafe,
    serial: 1,
  });
  await server.expectNoLine();

  server.send({
    v: 1,
    type: "event",
    event: "yapp_update",
    space: "space-1",
    channel: "channel-1",
    thread: null,
    instance: "app-2",
    sender: "b".repeat(64),
    payload: { type: "move", x: 6, nested: { constructor: { x: 1 } } },
    serial: 2,
  });
  await server.expectNoLine();

  server.send({ v: 1, type: "ping", t: 9 });
  const pong = await nextJson(server);
  assert.deepEqual(pong, { v: 1, type: "pong", t: 9 });
});

test("poll_closed reaches its handler with the results", async (t) => {
  const server = start(t);
  await handshake(server);

  server.send({
    v: 1,
    type: "event",
    event: "poll_closed",
    space: "space-1",
    channel: "channel-1",
    thread: null,
    poll: "poll-1",
    results: {
      question: "Lunch?",
      options: [{ text: "Pizza", count: 4 }],
      multiple: false,
      total_votes: 4,
      ended_at_ms: 5,
    },
  });

  const reply = await nextJson(server);
  assert.equal(reply.type, "set_profile");
  assert.equal(reply.about, "poll:poll-1:4");
});

test("send carries embeds and components and the handle edits", async (t) => {
  const server = start(t);
  await handshake(server);

  server.send(commandEvent("rich"));
  const sent = await nextJson(server);
  assert.equal(sent.type, "send_message");
  assert.equal(sent.text, "cards");
  assert.equal(sent.embeds[0].title, "Poll");
  assert.equal(sent.embeds[0].color, 3);
  assert.deepEqual(sent.embeds[0].fields, [{ name: "A", value: "1", inline: true }]);
  assert.equal(sent.components[0].buttons[0].custom_id, "vote:yes");
  assert.equal(sent.components[1].select.options[1].value, "2");
  server.send({
    v: 1,
    type: "reply",
    id: sent.id,
    ok: true,
    result: { message_id: "message-9" },
  });

  const edit = await nextJson(server);
  assert.equal(edit.type, "edit_message");
  assert.equal(edit.message_id, "message-9");
  assert.equal(edit.text, "edited");
  assert.equal(edit.embeds[0].description, "new card");
  assert.equal(edit.components[0].buttons[0].style, "danger");
  server.send({ v: 1, type: "reply", id: edit.id, ok: true, result: {} });

  const followUp = await nextJson(server);
  assert.equal(followUp.type, "set_profile");
  assert.equal(followUp.about, "rich:message-9");
});

test("onComponent declares its prefixes and answers component interactions", async (t) => {
  const server = start(t);
  await handshake(server);

  server.send(commandEvent("component"));
  const firstDeclaration = await nextJson(server);
  assert.equal(firstDeclaration.type, "declare_host");
  assert.deepEqual(firstDeclaration.components, ["vote:"]);
  assert.deepEqual(firstDeclaration.yapp, []);
  server.send({
    v: 1,
    type: "reply",
    id: firstDeclaration.id,
    ok: true,
    result: { components: 1, methods: 0 },
  });
  const declaration = await nextJson(server);
  assert.equal(declaration.type, "declare_host");
  assert.deepEqual(declaration.components, ["vote:", "boom:"]);
  assert.deepEqual(declaration.yapp, []);
  server.send({
    v: 1,
    type: "reply",
    id: declaration.id,
    ok: true,
    result: { components: 2, methods: 0 },
  });
  const registered = await nextJson(server);
  assert.equal(registered.type, "set_profile");
  assert.equal(registered.about, "component:registered");
  server.send({ v: 1, type: "reply", id: registered.id, ok: true, result: {} });

  const interaction = (customId, values = []) => ({
    v: 1,
    type: "event",
    event: "interaction",
    kind: "component",
    space: "space-1",
    channel: "channel-1",
    thread: null,
    call_id: "c".repeat(32),
    sender: "b".repeat(64),
    sender_device: "d".repeat(64),
    roles: ["e".repeat(64)],
    message: "m1",
    custom_id: customId,
    values,
  });

  server.send(interaction("vote:yes", ["2"]));
  const reply = await nextJson(server);
  assert.equal(reply.type, "interaction_reply");
  assert.equal(reply.space, "space-1");
  assert.equal(reply.sender, "b".repeat(64));
  assert.equal(reply.call_id, "c".repeat(32));
  assert.deepEqual(reply.ephemeral, { text: "yes:2" });
  server.send({ v: 1, type: "reply", id: reply.id, ok: true, result: {} });

  server.send(interaction("vote:ack"));
  const ack = await nextJson(server);
  assert.equal(ack.type, "interaction_reply");
  assert.equal(ack.ack, true);
  server.send({ v: 1, type: "reply", id: ack.id, ok: true, result: {} });

  server.send(interaction("vote:quit"));
  const refused = await nextJson(server);
  assert.equal(refused.error, "forbidden");
  server.send({ v: 1, type: "reply", id: refused.id, ok: true, result: {} });

  // A handler that throws answers the call `internal`, and its log is content-free.
  server.send(interaction("boom:now"));
  const internal = await nextJson(server);
  assert.equal(internal.type, "interaction_reply");
  assert.equal(internal.error, "internal");
  server.send({ v: 1, type: "reply", id: internal.id, ok: true, result: {} });
  assert.equal(server.stderr.includes("handler broke"), false);
  assert.match(server.stderr, /interaction handler failed: Error/);

  // No registered handler answers `unknown_method` at once.
  server.send(interaction("nobody:1"));
  const unknown = await nextJson(server);
  assert.equal(unknown.type, "interaction_reply");
  assert.equal(unknown.error, "unknown_method");
  server.send({ v: 1, type: "reply", id: unknown.id, ok: true, result: {} });
});

test("yapp().handle declares a method and dispatches its calls with dedupe", async (t) => {
  const server = start(t);
  await handshake(server);

  server.send(commandEvent("method"));
  const declaration = await nextJson(server);
  assert.equal(declaration.type, "declare_host");
  assert.equal(declaration.yapp.length, 1);
  assert.equal(declaration.yapp[0].instance, "a".repeat(32));
  assert.equal(declaration.yapp[0].method, "draw");
  assert.deepEqual(declaration.yapp[0].roles, ["c".repeat(64)]);
  assert.equal(declaration.yapp[0].cooldown_ms, 1000);
  assert.equal(declaration.yapp[0].params.properties.n.type, "integer");
  server.send({
    v: 1,
    type: "reply",
    id: declaration.id,
    ok: true,
    result: { components: 0, methods: 1 },
  });
  const registered = await nextJson(server);
  assert.equal(registered.about, "method:registered");
  server.send({ v: 1, type: "reply", id: registered.id, ok: true, result: {} });

  const call = {
    v: 1,
    type: "event",
    event: "interaction",
    kind: "yapp_call",
    space: "space-1",
    channel: "channel-1",
    thread: null,
    call_id: "1".repeat(32),
    sender: "b".repeat(64),
    sender_device: "d".repeat(64),
    roles: ["c".repeat(64)],
    message: "m1",
    instance: "a".repeat(32),
    method: "draw",
    params: { n: 7 },
  };
  server.send(call);
  const result = await nextJson(server);
  assert.equal(result.type, "interaction_reply");
  assert.deepEqual(result.result, { points: 14 });
  server.send({ v: 1, type: "reply", id: result.id, ok: true, result: {} });

  // The same call id again is not applied twice.
  server.send(call);
  const duplicate = await nextJson(server);
  assert.equal(duplicate.error, "rate_limited");
  server.send({ v: 1, type: "reply", id: duplicate.id, ok: true, result: {} });
});

test("bot.status reads the host counters", async (t) => {
  const server = start(t);
  await handshake(server);

  server.send(commandEvent("status"));
  const status = await nextJson(server);
  assert.equal(status.type, "status");
  server.send({
    v: 1,
    type: "reply",
    id: status.id,
    ok: true,
    result: {
      running: true,
      interactions: { received: 5, delivered: 4, replied: 3, timed_out: 1 },
    },
  });

  const followUp = await nextJson(server);
  assert.equal(followUp.type, "set_profile");
  assert.equal(followUp.about, "status:5");
});

// The cron fixture declares two jobs: the hello is answered with their declaration.
async function cronHandshake(server, hello = {}) {
  server.send({ v: 1, type: "hello", bot: "crons", account: "a".repeat(64), spaces: [], ...hello });
  const declare = await nextJson(server);
  assert.equal(declare.type, "schedule_declare");
  server.send({ v: 1, type: "reply", id: declare.id, ok: true, result: { declared: 2 } });
  return declare;
}

async function answerProfile(server, about) {
  const request = await nextJson(server);
  assert.equal(request.type, "set_profile");
  assert.equal(request.about, about);
  server.send({ v: 1, type: "reply", id: request.id, ok: true, result: {} });
}

function tick(name, tickId, missed = 0) {
  return { v: 1, type: "event", event: "tick", name, tick: tickId, scheduled_at_ms: 1, missed };
}

test("declared crons are sent on hello with their wire fields", async (t) => {
  const server = start(t, cronFixture);
  const declare = await cronHandshake(server);
  assert.deepEqual(declare.jobs, [
    { name: "count", every: "5m" },
    { name: "digest", cron: "0 9 * * *", tz: "+03:00", missed: "once" },
  ]);
});

test("a bot without crons declares only when an earlier run did", async (t) => {
  const server = start(t);
  server.send({ v: 1, type: "hello", bot: "testbot", account: "a".repeat(64), spaces: [], declared_crons: 1 });
  const profile = await nextJson(server);
  assert.equal(profile.type, "set_profile");
  const declare = await nextJson(server);
  assert.equal(declare.type, "schedule_declare");
  assert.deepEqual(declare.jobs, []);
});

test("a tick runs its job and is answered; a failing job is reported", async (t) => {
  const server = start(t, cronFixture);
  await cronHandshake(server);

  server.send(tick("count", "7", 2));
  await answerProfile(server, "count:2");
  const done = await nextJson(server);
  assert.equal(done.type, "tick_done");
  assert.equal(done.name, "count");
  assert.equal(done.tick, "7");
  assert.equal(done.ok, true);
  assert.equal(done.error, undefined);
  server.send({ v: 1, type: "reply", id: done.id, ok: true, result: { taken: true } });

  server.send(tick("digest", "8"));
  const failed = await nextJson(server);
  assert.equal(failed.type, "tick_done");
  assert.equal(failed.ok, false);
  assert.equal(failed.error, "Error");

  // The bot goes on: a tick without a job of its own reaches bot.on("tick").
  server.send(tick("orphan", "9"));
  await answerProfile(server, "generic:orphan");
  const generic = await nextJson(server);
  assert.equal(generic.type, "tick_done");
  assert.equal(generic.ok, true);
});

test("bot.cron schedules at runtime and removeCron removes", async (t) => {
  const server = start(t, cronFixture);
  await cronHandshake(server);

  server.send(commandEvent("remind"));
  const set = await nextJson(server);
  assert.equal(set.type, "schedule_set");
  assert.equal(set.name, "reminder:1");
  assert.equal(set.every, "1d");
  server.send({ v: 1, type: "reply", id: set.id, ok: true, result: { name: "reminder:1", next_ms: 5 } });
  await answerProfile(server, "cron:5");

  server.send(commandEvent("cronlist"));
  const list = await nextJson(server);
  assert.equal(list.type, "schedule_list");
  server.send({ v: 1, type: "reply", id: list.id, ok: true, result: { jobs: [{ name: "a" }], max_jobs: 64 } });
  await answerProfile(server, "jobs:1");

  server.send(commandEvent("unremind"));
  const removed = await nextJson(server);
  assert.equal(removed.type, "schedule_remove");
  assert.equal(removed.name, "reminder:1");
  server.send({ v: 1, type: "reply", id: removed.id, ok: true, result: { removed: true } });
  await answerProfile(server, "removed:true");
});

test("ready and Space lifecycle events reach their handlers", async (t) => {
  const server = start(t, cronFixture);
  await cronHandshake(server);
  server.send({ v: 1, type: "event", event: "ready", spaces: [{ id: "s1", name: "S" }], syncing: [], online: true });
  await answerProfile(server, "ready:1:true");
  server.send({ v: 1, type: "event", event: "space_joined", space: "s2", name: "T", synced: false });
  await answerProfile(server, "joined:s2");
  server.send({ v: 1, type: "event", event: "space_left", space: "s1", name: "S", reason: "banned" });
  await answerProfile(server, "left:s1:banned");
});

test("stop runs its handlers within the grace, then the bot exits", async (t) => {
  const server = start(t, cronFixture);
  await cronHandshake(server);
  const exited = new Promise((resolve) => server.child.once("exit", (code) => resolve(code)));
  server.send({ v: 1, type: "event", event: "stop", grace_ms: 3000 });
  await answerProfile(server, "bye");
  const code = await Promise.race([
    exited,
    new Promise((_, reject) => setTimeout(() => reject(new Error("still running")), 2500)),
  ]);
  assert.equal(code, 0);
});
