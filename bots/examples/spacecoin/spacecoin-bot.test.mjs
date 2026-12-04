// The Spacecoin bot against a fake server: the card's host calls and /coin commands share one
// ledger in kv, the bot is the only authority, nothing double-spends, a restart resumes.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { readInfo } from "./yapp/ledger.js";

const here = dirname(fileURLToPath(import.meta.url));
const script = join(here, "spacecoin-bot.mjs");
const BOT = "b".repeat(64);
// Real ids: a Space and a card instance are 64 hex characters, and the server refuses a kv key
// over 128 bytes, as the bot host does.
const SPACE = "5c".repeat(32);
const S = SPACE.slice(0, 24);
const INSTANCE = "1f".repeat(32);
const MAX_KEY_BYTES = 128;
const OWNER = "0f".repeat(32);
const ADA = "a1".repeat(32);
const EMRE = "e1".repeat(32);
const MEMBERS = {
  [OWNER]: { account: OWNER, name: "Owner", owner: true, admin: false, roles: [], bot: false },
  [ADA]: { account: ADA, name: "Ada", owner: false, admin: false, roles: [], bot: false },
  [EMRE]: { account: EMRE, name: "Emre", owner: false, admin: false, roles: [], bot: false },
};
const addrOf = (account) => account.slice(0, 4).padEnd(64, "0");
const codeOf = (account) => addrOf(account).slice(0, 12);

class FakeServer {
  constructor({ kv = new Map() } = {}) {
    this.kv = kv;
    this.updates = [];
    this.pending = [];
    this.waiters = [];
    this.stderr = "";
    this.closed = false;
    this.calls = 0;
    this.child = spawn(process.execPath, [script], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
    createInterface({ input: this.child.stdout }).on("line", (line) => this._line(line));
    this.child.stderr.on("data", (chunk) => { this.stderr += chunk; });
    this.child.on("exit", () => { this.closed = true; });
  }
  send(message) { if (!this.closed) this.child.stdin.write(`${JSON.stringify(message)}\n`); }
  reply(request, result = {}) { this.send({ v: 1, type: "reply", id: request.id, ok: true, result }); }
  fail(request, error) { this.send({ v: 1, type: "reply", id: request.id, ok: false, error, message: error }); }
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
    const key = request.type === "kv_list" ? request.prefix ?? "" : request.key;
    if (request.type.startsWith("kv_") && Buffer.byteLength(key ?? "") > MAX_KEY_BYTES) {
      this.fail(request, "invalid");
      return;
    }
    switch (request.type) {
      case "send_yapp":
        this.reply(request, { instance: INSTANCE, message_id: "m1", self_addr: "s".repeat(64) });
        return;
      case "get_member": {
        const member = MEMBERS[request.account];
        if (member) this.reply(request, { member });
        else this.fail(request, "not_found");
        return;
      }
      case "kv_get": this.reply(request, { value: this.kv.get(request.key) ?? null }); return;
      case "kv_set":
        this.kv.set(request.key, JSON.parse(JSON.stringify(request.value)));
        this.reply(request);
        return;
      case "kv_delete":
        this.reply(request, { deleted: this.kv.delete(request.key) });
        return;
      case "kv_list": {
        const prefix = request.prefix ?? "";
        const all = [...this.kv.keys()].filter((key) => key.startsWith(prefix)).sort();
        const at = request.after ? all.findIndex((key) => key > request.after) : 0;
        const limit = request.limit ?? 100;
        const page = all.slice(at < 0 ? all.length : at, (at < 0 ? all.length : at) + limit);
        this.reply(request, { keys: page, next: page.length === limit ? page[page.length - 1] : null });
        return;
      }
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
  /** A member's /coin command; resolves with the bot's reply text, which only they get. */
  async coin(account, args, mentions = [], { name = "coin", via } = {}) {
    const answer = await this.command(account, args, mentions, { name, via });
    assert.equal(answer.ephemeral, true, `a command's answer is the invoker's alone: ${answer.text}`);
    return answer.text;
  }
  /** A command event; resolves with the bot's whole answer (text, components). */
  async command(account, args, mentions = [], { name = "coin", via } = {}) {
    const id = `cmd${++this.calls}`;
    this.send({
      v: 1, type: "event", event: "command", space: SPACE, channel: "c", thread: null,
      name, args, options: {}, mentions: { users: mentions, roles: [], everyone: false }, invoker: { account, name: MEMBERS[account]?.name ?? "", bot: false },
      message: { id, author: { account, name: "", bot: false }, text: `/${name} ${args}`, reply_to: null, attachments: [], created_at_ms: 0 },
      ...(via ? { via } : {}),
    });
    return this.next("send_message", (request) => request.reply_to === id);
  }
  admin(account, args) {
    return this.coin(account, args, [], { name: "coinadmin" });
  }
  /** A press on one of the bot's buttons; resolves with the ephemeral answer's text. */
  async press(account, customId) {
    const callId = (++this.calls).toString(16).padStart(32, "0");
    this.send({
      v: 1, type: "event", event: "interaction", kind: "component", space: SPACE, channel: "c", thread: null,
      call_id: callId, sender: account, sender_device: "d".repeat(64), roles: [], message: "m9",
      custom_id: customId, values: [],
    });
    const answer = await this.next("interaction_reply", (request) => request.call_id === callId);
    return answer.ephemeral?.text ?? JSON.stringify(answer);
  }
  /** A member's host call from the card; resolves with the bot's result. */
  async call(account, method, params = {}) {
    const callId = (++this.calls).toString(16).padStart(32, "0");
    this.send({
      v: 1, type: "event", event: "interaction", kind: "yapp_call", space: SPACE, channel: "c", thread: null,
      call_id: callId, sender: account, sender_addr: addrOf(account), sender_device: "d".repeat(64),
      roles: MEMBERS[account]?.roles ?? [], message: "m1", instance: INSTANCE, method, params,
    });
    const answer = await this.next("interaction_reply", (request) => request.call_id === callId);
    return answer.result ?? { error: answer.error };
  }
  lastState() {
    return readInfo(this.updates[this.updates.length - 1]?.payload);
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

async function boot(server) {
  server.send({ v: 1, type: "hello", bot: "spacecoin", account: BOT, spaces: [] });
  const registered = await server.next("register_commands");
  assert.deepEqual(
    registered.commands.map((command) => [command.name, Boolean(command.admin), Boolean(command.destructive)]),
    [["coin", false, false], ["coinadmin", true, true]]
  );
}

async function started(t, kv) {
  const server = new FakeServer({ kv });
  t.after(() => server.close());
  await boot(server);
  assert.match(await server.coin(ADA, "start"), /ready/);
  return server;
}

test("the card's claim grants once per cooldown; the card update carries no balance", async (t) => {
  const server = await started(t);
  const posted = await server.next("send_yapp");
  assert.equal(posted.yapp, "package:spacecoin.xdc");
  const info = await server.call(ADA, "info");
  assert.equal(info.spacecoin, 1, "the page's probe finds a Spacecoin bot");
  const first = await server.call(ADA, "claim");
  assert.equal(first.ok, true);
  assert.equal(first.balance, 10);
  const second = await server.call(ADA, "claim");
  assert.equal(second.ok, false);
  assert.equal(second.code, "cooldown");
  assert.ok(second.wait_ms > 4 * 60_000 && second.wait_ms <= 5 * 60_000);
  const state = server.lastState();
  assert.equal(state.config.claim_amount, 10);
  for (const update of server.updates) {
    assert.deepEqual(Object.keys(update.payload).sort(), ["config", "feed", "kind", "seq", "type", "v"]);
    assert.ok(Buffer.byteLength(JSON.stringify(update.payload)) < 2_000, "a small, fixed-size update");
  }
  const published = JSON.stringify(server.updates.map((update) => update.payload));
  assert.equal(published.includes(ADA), false, "no account id is published");
  assert.equal(/"(balance|b|rows)"/.test(published), false, "no balance is published");
});

test("shop, transfers and admin commands share the one ledger", async (t) => {
  const server = await started(t);
  await server.call(ADA, "claim");
  const poor = await server.call(ADA, "buy", { item: "elma", n: 1 });
  assert.equal(poor.ok, false);
  assert.equal(poor.code, "insufficient");
  assert.match(await server.coin(ADA, "buy elma"), /Not enough coins/);

  // Only the Space owner, an Admin or a Spacecoin admin role.
  assert.match(await server.admin(ADA, `grant @${ADA} 100`), /Only the Space owner/);
  assert.match(await server.coin(ADA, `grant @${ADA} 100`), /^Usage/, "/coin has no admin actions");
  assert.match(await server.admin(OWNER, `grant @${ADA} 100`), /Granted 100: they have 110/);
  const bought = await server.call(ADA, "buy", { item: "elma", n: 2 });
  assert.deepEqual([bought.ok, bought.balance, bought.elma], [true, 60, 2]);
  assert.match(await server.coin(ADA, "buy elma 1"), /35 coins and 3 elma/);

  assert.match(await server.coin(ADA, `transfer @${EMRE} 15`), /you have 20/);
  // A typed `@Name` is the event's mention.
  assert.match(await server.coin(ADA, "transfer @Emre 1", [BOT, EMRE]), /you have 19/);
  assert.match(await server.coin(ADA, `transfer @${EMRE} -1`), /^Usage/);
  await server.coin(EMRE, `transfer @${ADA} 1`);
  assert.match(await server.coin(ADA, `transfer @${EMRE} 999`), /Not enough coins/);
  // Emre opens the card; Ada pays by Emre's wallet code, after confirming his name.
  await server.call(EMRE, "info");
  await server.call(EMRE, "claim");
  const asked = await server.call(ADA, "transfer", { to: codeOf(EMRE), amount: 5 });
  assert.deepEqual([asked.ok, asked.to_name, asked.to_code, asked.amount, asked.balance], [true, "Emre", codeOf(EMRE), 5, undefined]);
  assert.equal(server.kv.get(`sc:${S}:a:${ADA}`).balance, 20, "nothing moves before Confirm");
  const paid = await server.call(ADA, "confirm", { token: asked.token });
  assert.deepEqual([paid.ok, paid.balance, paid.to_name], [true, 15, "Emre"]);
  assert.equal((await server.call(ADA, "confirm", { token: asked.token })).code, "expired", "one confirm");
  assert.equal((await server.call(ADA, "transfer", { to: "zzzzzzzz", amount: 5 })).code, "unknown_member");

  assert.match(await server.admin(EMRE, "price elma 5"), /Only the Space owner/);
  assert.match(await server.admin(OWNER, "price elma 5"), /Elma now costs 5/);
  assert.match(await server.admin(OWNER, "cooldown 0"), /wait 0 min/);
  assert.equal((await server.call(EMRE, "claim")).ok, true, "no cooldown any more");
  assert.match(await server.admin(OWNER, `reset @${ADA}`), /reset/);
  assert.match(await server.coin(ADA, "balance"), /You have 0 coins and 0 elma/);
  const state = server.lastState();
  assert.equal(state.config.prices.elma, 5);
  assert.equal(state.config.cooldown_ms, 0);
  assert.match(await server.coin(ADA, "fly"), /^Usage/);
});

test("concurrent spends never double-spend", async (t) => {
  const server = await started(t);
  await server.admin(OWNER, `grant @${ADA} 20`);
  await server.call(EMRE, "info");
  await server.call(EMRE, "claim");
  const first = await server.call(ADA, "transfer", { to: codeOf(EMRE), amount: 10 });
  const second = await server.call(ADA, "transfer", { to: codeOf(EMRE), amount: 10 });
  const spends = await Promise.all([
    server.call(ADA, "confirm", { token: first.token }),
    server.call(ADA, "buy", { item: "elma", n: 1 }),
    server.coin(ADA, `transfer @${OWNER} 10`),
    server.call(ADA, "confirm", { token: second.token }),
    server.call(ADA, "confirm", { token: first.token }),
  ]);
  const succeeded = spends.filter((answer) =>
    typeof answer === "string" ? answer.startsWith("Sent") : answer.ok
  ).length;
  const ada = server.kv.get(`sc:${S}:a:${ADA}`);
  const emre = server.kv.get(`sc:${S}:a:${EMRE}`);
  const owner = server.kv.get(`sc:${S}:a:${OWNER}`);
  assert.ok(ada.balance >= 0);
  assert.equal(ada.balance + ada.elma * 25 + (emre.balance - 10) + (owner?.balance ?? 0), 20, "nothing made or lost");
  assert.equal(succeeded, 2, "20 coins pay for exactly two transfers of 10");
  assert.equal(ada.balance, 0);
});

test("a restarted bot resumes the ledger and the card", async (t) => {
  const kv = new Map();
  const first = new FakeServer({ kv });
  await boot(first);
  await first.coin(ADA, "start");
  await first.call(ADA, "claim");
  await first.close();

  const second = new FakeServer({ kv });
  t.after(() => second.close());
  await boot(second);
  const declared = await second.next("declare_host", (request) => request.yapp.length >= 4);
  assert.deepEqual(declared.yapp.map((method) => method.method).sort(), ["buy", "claim", "info", "transfer"]);
  const again = await second.call(ADA, "claim");
  assert.equal(again.code, "cooldown", "the cooldown survived the restart");
  assert.match(await second.coin(ADA, "balance"), /You have 10 coins/);
});

test("a transfer the AI ran waits for the invoker's own Confirm", async (t) => {
  const server = await started(t);
  await server.admin(OWNER, `grant @${ADA} 50`);
  // The AI's command line names Emre by id; nothing moves yet.
  const card = await server.command(ADA, `transfer @${EMRE} 30`, [], { via: "ai" });
  const buttons = card.components[0].buttons;
  assert.match(card.text, /send 30 coins to Emre \(@e1e1e1e1e1e1\) for you. Nothing moves until you confirm/);
  assert.equal(card.ephemeral, undefined, "the card with its buttons stays in the channel");
  assert.equal(server.kv.get(`sc:${S}:a:${ADA}`).balance, 50);
  // Someone else cannot press it; the invoker can, once.
  assert.match(await server.press(EMRE, buttons[0].custom_id), /Only the member/);
  assert.equal(server.kv.get(`sc:${S}:a:${ADA}`).balance, 50);
  assert.match(await server.press(ADA, buttons[0].custom_id), /Sent 30 coins: you have 20/);
  assert.match(await server.press(ADA, buttons[0].custom_id), /already decided/);
  assert.equal(server.kv.get(`sc:${S}:a:${EMRE}`).balance, 30);

  // Cancel moves nothing; a newer request replaces an older card.
  const older = await server.command(ADA, "buy elma 1", [], { via: "ai" });
  const newer = await server.command(ADA, `transfer @${EMRE} 5`, [], { via: "ai" });
  assert.match(await server.press(ADA, older.components[0].buttons[0].custom_id), /already decided/);
  assert.match(await server.press(ADA, newer.components[0].buttons[1].custom_id), /Cancelled/);
  assert.equal(server.kv.get(`sc:${S}:a:${ADA}`).balance, 20);

  // The AI's `@Name` never becomes a mention's account: ids only.
  assert.match(await server.coin(ADA, "transfer @Emre 1", [BOT, EMRE], { via: "ai" }), /^Usage/);
  // /coinadmin is never the AI's, even for the Space owner.
  assert.match(await server.coin(OWNER, `grant @${ADA} 1`, [], { name: "coinadmin", via: "ai" }), /by typing it/);
  assert.equal(server.kv.get(`sc:${S}:a:${ADA}`).balance, 20);
});

test("a transfer interrupted between its writes is finished from its journal", async (t) => {
  const kv = new Map();
  kv.set(`scj:${S}`, { v: 1, accounts: {
    [ADA]: { balance: 5, elma: 0, last_claim_ms: 0, addr: null, addr_instance: null, name: "Ada" },
    [EMRE]: { balance: 15, elma: 0, last_claim_ms: 0, addr: null, addr_instance: null, name: "Emre" },
  } });
  // The crash came after Ada's write and before Emre's.
  kv.set(`sc:${S}:a:${ADA}`, { v: 1, balance: 5, elma: 0, last_claim_ms: 0 });
  kv.set(`sc:${S}:a:${EMRE}`, { v: 1, balance: 5, elma: 0, last_claim_ms: 0 });
  const server = new FakeServer({ kv });
  t.after(() => server.close());
  await boot(server);
  assert.match(await server.coin(EMRE, "balance"), /You have 15 coins/);
  assert.equal(kv.has(`scj:${S}`), false);
  // A finished transfer leaves no journal behind.
  assert.match(await server.coin(EMRE, `transfer @${ADA} 5`), /you have 10/);
  assert.equal(kv.has(`scj:${S}`), false);
});

test("two presses at once spend once, and a non-member recipient gets no card", async (t) => {
  const server = await started(t);
  await server.admin(OWNER, `grant @${ADA} 50`);
  const card = await server.command(ADA, `transfer @${EMRE} 30`, [], { via: "ai" });
  const confirm = card.components[0].buttons[0].custom_id;
  const answers = await Promise.all([server.press(ADA, confirm), server.press(ADA, confirm), server.press(ADA, confirm)]);
  assert.equal(answers.filter((text) => /Sent 30 coins/.test(text)).length, 1, answers.join(" | "));
  assert.equal(server.kv.get(`sc:${S}:a:${ADA}`).balance, 20);
  assert.equal(server.kv.get(`sc:${S}:a:${EMRE}`).balance, 30);
  const stranger = "5a".repeat(32);
  assert.match(await server.coin(ADA, `transfer @${stranger} 5`, [], { via: "ai" }), /not a member/);
});

test("expired confirmations are swept at a restart", async (t) => {
  const kv = new Map();
  kv.set(`scp:${"1".repeat(24)}`, { v: 1, space: SPACE, invoker: ADA, expires_ms: 1 });
  kv.set(`scpi:${S}:${ADA}`, { v: 1, nonce: "1".repeat(24) });
  kv.set(`scp:${"2".repeat(24)}`, { v: 1, space: SPACE, invoker: EMRE, expires_ms: Date.now() + 60_000 });
  const server = new FakeServer({ kv });
  t.after(() => server.close());
  await boot(server);
  await server.coin(ADA, "balance");
  assert.equal(kv.has(`scp:${"1".repeat(24)}`), false);
  assert.equal(kv.has(`scpi:${S}:${ADA}`), false);
  assert.equal(kv.has(`scp:${"2".repeat(24)}`), true, "a live one stays");
});

test("a member's answers carry only that member's own balance", async (t) => {
  const server = await started(t);
  await server.admin(OWNER, `grant @${ADA} 77`);
  await server.call(EMRE, "info");
  const emre = await server.call(EMRE, "claim");
  assert.equal(emre.balance, 10);
  const ada = await server.call(ADA, "info");
  assert.equal(ada.balance, 77);
  const asked = await server.call(ADA, "transfer", { to: codeOf(EMRE), amount: 7 });
  assert.deepEqual(Object.keys(asked).sort(), ["amount", "ok", "to_code", "to_name", "token"], "the payee's balance is not in it");
  const paid = await server.call(ADA, "confirm", { token: asked.token });
  assert.equal(paid.balance, 70);
  assert.deepEqual(
    Object.keys(paid).sort(),
    ["amount", "balance", "config", "elma", "ok", "to_code", "to_name", "wait_ms"],
    "the payer's own figures only"
  );
  assert.equal((await server.call(EMRE, "info")).balance, 17);
});

test("nobody reads another member's balance, and the card's lines name no one", async (t) => {
  const server = await started(t);
  await server.admin(OWNER, `grant @${ADA} 40`);
  await server.call(ADA, "info");
  await server.call(EMRE, "info");
  assert.match(await server.coin(EMRE, `balance @${ADA}`), /^Usage/);
  assert.match(await server.coin(EMRE, "balance @Ada", [ADA]), /^Usage/);
  assert.match(await server.coin(ADA, "balance"), /You have 40 coins/);
  await server.call(ADA, "claim");
  await server.coin(ADA, `transfer @${EMRE} 5`);
  const published = JSON.stringify(server.updates.map((update) => update.payload));
  for (const secret of [addrOf(ADA), addrOf(EMRE), codeOf(ADA), "Ada", "Emre", ADA, EMRE]) {
    assert.equal(published.includes(secret), false, `the card shows ${secret}`);
  }
  const lines = server.lastState().feed;
  assert.deepEqual(lines.map((line) => Object.keys(line).sort()), lines.map(() => ["at", "k", "x"]));
});

test("one waiting confirmation per member, expired ones swept at every new one", async (t) => {
  const kv = new Map();
  const server = await started(t, kv);
  await server.admin(OWNER, `grant @${ADA} 50`);
  await server.call(EMRE, "claim");
  kv.set(`scp:${"3".repeat(24)}`, { v: 1, space: SPACE, invoker: EMRE, card: true, expires_ms: 1 });
  kv.set(`scpi:${S}:${EMRE}`, { v: 1, nonce: "3".repeat(24) });
  const tokens = [];
  for (let index = 0; index < 30; index += 1) {
    tokens.push((await server.call(ADA, "transfer", { to: codeOf(EMRE), amount: 1 })).token);
  }
  const waiting = [...kv.keys()].filter((key) => key.startsWith("scp:"));
  assert.deepEqual(waiting, [`scp:${tokens.at(-1)}`], "the newest one only; the expired one is gone");
  assert.equal(kv.has(`scpi:${S}:${EMRE}`), false);
  assert.equal((await server.call(ADA, "confirm", { token: tokens[0] })).code, "expired");
  // The AI's card replaces it too.
  await server.command(ADA, "buy elma 1", [], { via: "ai" });
  assert.equal((await server.call(ADA, "confirm", { token: tokens.at(-1) })).code, "expired");
  assert.equal([...kv.keys()].filter((key) => key.startsWith("scp:")).length, 1);
});

test("a confirmation is decided only where it was made", async (t) => {
  const server = await started(t);
  await server.admin(OWNER, `grant @${ADA} 50`);
  await server.call(EMRE, "claim");
  // The AI's buy card: its nonce on the Yapp's confirm moves nothing.
  const card = await server.command(ADA, "buy elma 1", [], { via: "ai" });
  const nonce = card.components[0].buttons[0].custom_id.split(":")[2];
  const misused = await server.call(ADA, "confirm", { token: nonce });
  assert.deepEqual([misused.ok, misused.code], [false, "invalid"]);
  assert.equal(server.kv.get(`sc:${S}:a:${ADA}`).balance, 50);
  assert.match(await server.press(ADA, card.components[0].buttons[0].custom_id), /Bought 1 elma/);
  // The Yapp's transfer: its token on a button moves nothing.
  const asked = await server.call(ADA, "transfer", { to: codeOf(EMRE), amount: 5 });
  assert.match(await server.press(ADA, `sc:ok:${asked.token}`), /no longer valid/);
  assert.equal(server.kv.get(`sc:${S}:a:${ADA}`).balance, 25);
  assert.equal((await server.call(ADA, "confirm", { token: asked.token })).ok, true);
});

test("a purchase never costs more than the member agreed to", async (t) => {
  const server = await started(t);
  await server.admin(OWNER, `grant @${ADA} 100`);
  const card = await server.command(ADA, "buy elma 2", [], { via: "ai" });
  assert.match(card.text, /buy 2 elma for 50 coins for you/);
  await server.admin(OWNER, "price elma 30");
  assert.match(await server.press(ADA, card.components[0].buttons[0].custom_id), /price changed \(60 coins now\): nothing was bought/);
  assert.equal(server.kv.get(`sc:${S}:a:${ADA}`).balance, 100);
  const refused = await server.call(ADA, "buy", { item: "elma", n: 1, max_cost: 25 });
  assert.deepEqual([refused.ok, refused.code, refused.cost], [false, "price_changed", 30]);
  const bought = await server.call(ADA, "buy", { item: "elma", n: 1, max_cost: 30 });
  assert.deepEqual([bought.ok, bought.balance], [true, 70]);
});
