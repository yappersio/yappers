import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { MAX_LINE_BYTES } from "../yappers-bot.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const fixture = join(here, "..", "fixtures", "fixture.mjs");

class FakeServer {
  constructor() {
    this.child = spawn(process.execPath, [fixture], {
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

function start(t) {
  const server = new FakeServer();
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
