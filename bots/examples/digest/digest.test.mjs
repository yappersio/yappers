import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const script = join(here, "digest.mjs");

// Answers every request like the host would, keeps the kv store, and lets a test wait for
// the next request of one type.
class FakeServer {
  constructor() {
    this.kv = new Map();
    this.pending = [];
    this.waiters = [];
    this.stderr = "";
    this.child = spawn(process.execPath, [script], {
      stdio: ["pipe", "pipe", "pipe"],
      windowsHide: true,
    });
    createInterface({ input: this.child.stdout }).on("line", (line) => this._line(line));
    this.child.stderr.on("data", (chunk) => {
      this.stderr += chunk;
    });
    this.exited = new Promise((resolve) => this.child.once("exit", resolve));
  }

  send(message) {
    this.child.stdin.write(`${JSON.stringify(message)}\n`);
  }

  _line(line) {
    const request = JSON.parse(line);
    const result = this._answer(request);
    this.send({ v: 1, type: "reply", id: request.id, ok: true, result });
    const index = this.waiters.findIndex((waiter) => waiter.type === request.type);
    if (index >= 0) {
      const [waiter] = this.waiters.splice(index, 1);
      clearTimeout(waiter.timer);
      waiter.resolve(request);
    } else {
      this.pending.push(request);
    }
  }

  _answer(request) {
    switch (request.type) {
      case "kv_get":
        return { value: this.kv.get(request.key) ?? null };
      case "kv_set":
        this.kv.set(request.key, request.value);
        return {};
      case "kv_delete":
        return { deleted: this.kv.delete(request.key) };
      case "list_members":
        return { members: [{ account: "a" }, { account: "b" }, { account: "c" }], next: null };
      case "send_message":
        return { message_id: "m1" };
      default:
        return {};
    }
  }

  next(type) {
    const index = this.pending.findIndex((request) => request.type === type);
    if (index >= 0) return Promise.resolve(this.pending.splice(index, 1)[0]);
    return new Promise((resolve, reject) => {
      const timer = setTimeout(
        () => reject(new Error(`no ${type}; stderr:\n${this.stderr}`)),
        5000
      );
      this.waiters.push({ type, resolve, timer });
    });
  }
}

const event = (name, fields) => ({ v: 1, type: "event", event: name, ...fields });

test("member counts every 5 minutes, a daily digest, and counts kept on stop", async (t) => {
  const server = new FakeServer();
  t.after(() => server.child.kill());
  server.send({
    v: 1,
    type: "hello",
    bot: "digest",
    account: "b".repeat(64),
    spaces: [{ id: "s1", name: "Club" }],
  });
  const declared = await server.next("schedule_declare");
  assert.deepEqual(
    declared.jobs.map((job) => [job.name, job.every ?? job.cron, job.missed ?? "skip"]),
    [
      ["member-count", "5m", "skip"],
      ["daily-digest", "0 9 * * *", "once"],
    ]
  );
  await server.next("register_commands");

  server.send(
    event("command", {
      space: "s1",
      channel: "c1",
      thread: null,
      name: "digest",
      args: "here",
      message: { id: "x1", text: "/digest here" },
    })
  );
  assert.equal((await server.next("kv_set")).key, "digest:channel:s1");
  await server.next("send_message");

  for (const id of ["1", "2"]) {
    server.send(event("message_created", { space: "s1", channel: "c1", message: { id } }));
  }
  server.send(event("member_joined", { space: "s1", account: "d", name: "Dee" }));

  server.send(event("tick", { name: "member-count", tick: "1", scheduled_at_ms: 1, missed: 0 }));
  await server.next("list_members");
  const done = await server.next("tick_done");
  assert.deepEqual([done.name, done.tick, done.ok], ["member-count", "1", true]);
  assert.match(server.stderr, /Club has 3 members/);

  server.send(event("tick", { name: "daily-digest", tick: "2", scheduled_at_ms: 1, missed: 1 }));
  const digest = await server.next("send_message");
  assert.equal(digest.channel, "c1");
  assert.equal(
    digest.text,
    "Daily digest (late: the bot was away): 2 messages and 1 new members since the last one."
  );
  const digestDone = await server.next("tick_done");
  assert.equal(digestDone.ok, true);
  assert.deepEqual(server.kv.get("digest:counts"), { s1: { messages: 0, joins: 0 } });

  server.send(event("message_created", { space: "s1", channel: "c1", message: { id: "3" } }));
  server.send(event("stop", { grace_ms: 3000 }));
  assert.equal(await server.exited, 0);
  assert.deepEqual(server.kv.get("digest:counts"), { s1: { messages: 1, joins: 0 } });
});
