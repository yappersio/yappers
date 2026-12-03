// A small, dependency-free SDK for yappers-server bots.
// The server speaks one JSON object per line over stdin and stdout.

import { createInterface } from "node:readline";

export const MAX_LINE_BYTES = 256 * 1024;

const EVENT_ALIASES = {
  message: "message_created",
};

const FORBIDDEN_KEYS = new Set(["__proto__", "constructor", "prototype"]);

// The most call ids the SDK remembers for `dedupe`.
const DEDUPE_CAPACITY = 1024;

// A handler failure logged without its message or stack (content-free by design).
function errorSummary(error) {
  const name =
    error && typeof error.name === "string" && error.name
      ? error.name
      : typeof error;
  const code =
    error && typeof error.code === "string" && error.code
      ? ` ${error.code.slice(0, 40)}`
      : "";
  return `${name}${code}`;
}

// A Yapp payload is data, never code: plain objects only, at most eight levels
// deep, and no key that could reach an object's prototype.
function safePayload(value, depth = 0) {
  if (depth > 8) return false;
  if (Array.isArray(value)) {
    return value.every((item) => safePayload(item, depth + 1));
  }
  if (value && typeof value === "object") {
    const proto = Object.getPrototypeOf(value);
    if (proto !== Object.prototype && proto !== null) return false;
    for (const key of Object.keys(value)) {
      if (FORBIDDEN_KEYS.has(key) || !safePayload(value[key], depth + 1)) return false;
    }
    return true;
  }
  return value === null || ["string", "number", "boolean"].includes(typeof value);
}

export class BotError extends Error {
  constructor(code, message, reply) {
    super(message || code);
    this.name = "BotError";
    this.code = code;
    this.reply = reply;
  }
}

// `crons` declares the bot's scheduled jobs: `[{name, every: "5m" | cron: "0 9 * * *", tz?,
// missed?, run}]`. The host keeps them and sends a `tick` when one is due.
export function createBot({ crons } = {}) {
  return new Bot(process.stdin, process.stdout, { crons });
}

// An interval such as `5m`, `1h30m` or `1d`; anything else is a cron expression.
const INTERVAL = /^\s*(\d+[smhd])+\s*$/;

// A job's wire fields from `(name, "5m" | "0 9 * * *" | {every|cron, tz, missed})`.
function cronFields(name, spec) {
  if (typeof name !== "string" || name.length === 0) {
    throw new BotError("invalid", "a scheduled job needs a name");
  }
  const when =
    typeof spec === "string" ? (INTERVAL.test(spec) ? { every: spec } : { cron: spec }) : spec;
  if (!when || typeof when !== "object") {
    throw new BotError("invalid", `job ${name} needs every or cron`);
  }
  return {
    name,
    every: when.every ?? undefined,
    cron: when.cron ?? undefined,
    tz: when.tz ?? undefined,
    missed: when.missed ?? undefined,
  };
}

class Bot {
  constructor(input, output, { crons } = {}) {
    this._input = input;
    this._output = output;
    this._nextId = 1;
    this._pending = new Map();
    this._handlers = new Map();
    // Yapp update handlers: instance -> Map(payload.type -> handlers).
    this._yappHandlers = new Map();
    // Component handlers: custom-id prefix -> handlers; Yapp host methods per instance.
    this._componentHandlers = new Map();
    this._methodHandlers = new Map();
    this._methodDeclarations = [];
    this._dedupe = new Set();
    this._closed = false;
    this._stopping = false;
    // Scheduled jobs: name -> {fields, run, declared}.
    this._crons = new Map();
    for (const job of crons ?? []) {
      const { run, ...spec } = job ?? {};
      if (typeof run !== "function") {
        throw new BotError("invalid", `job ${spec.name} needs a run function`);
      }
      if (this._crons.has(spec.name)) {
        throw new BotError("invalid", `job ${spec.name} is declared twice`);
      }
      this._crons.set(spec.name, { fields: cronFields(spec.name, spec), run, declared: true });
    }
    this.hello = null;
    this.name = null;
    this.account = null;
    this.spaces = [];
    // The bot's own key-value storage on the server: sealed, kept across restarts, 256 MiB
    // unless the operator set another total.
    this.kv = {
      get: (key) => this._request("kv_get", { key }).then((r) => r.value ?? null),
      set: (key, value) => this._request("kv_set", { key, value }),
      delete: (key) => this._request("kv_delete", { key }),
      list: ({ prefix, after, limit } = {}) =>
        this._request("kv_list", {
          prefix: prefix ?? undefined,
          after: after ?? undefined,
          limit: limit ?? undefined,
        }),
    };

    const lines = createInterface({ input, crlfDelay: Infinity });
    lines.on("line", (line) => this._handleLine(line));
    lines.on("close", () => this._handleClose());
    this._lines = lines;
  }

  // Listen for an event. "message" is a short alias for "message_created".
  on(eventName, handler) {
    const name = EVENT_ALIASES[eventName] || eventName;
    const handlers = this._handlers.get(name) || [];
    handlers.push(handler);
    this._handlers.set(name, handlers);
    return this;
  }

  // Sends a message: text with optional embeds and components. The result also
  // carries `edit({text, embeds, components})`. `ephemeral: true` with `replyTo` a
  // recent command invocation sends it to the invoker alone (as a DM).
  async send({ space, channel, text, thread, replyTo, files, sticker, embeds, components, ephemeral } = {}) {
    const result = await this._request("send_message", {
      space,
      channel,
      thread: thread ?? undefined,
      text,
      reply_to: replyTo ?? undefined,
      files: files ?? undefined,
      sticker: sticker ?? undefined,
      embeds: embeds ?? undefined,
      components: components ?? undefined,
      ephemeral: ephemeral === true ? true : undefined,
    });
    return this._messageHandle(space, channel, result);
  }

  // Edits the message a send answered, replacing its text and rich parts.
  editMessage({ space, channel, messageId, text, embeds, components } = {}) {
    return this._request("edit_message", {
      space,
      channel,
      message_id: messageId,
      text,
      embeds: embeds ?? undefined,
      components: components ?? undefined,
    });
  }

  _messageHandle(space, channel, result) {
    const handle = { ...result };
    handle.edit = (changes = {}) =>
      this.editMessage({
        space,
        channel,
        messageId: result.message_id,
        ...changes,
      });
    return handle;
  }

  // Reply to the event (or command) you received from a handler.
  reply(message, text) {
    const event = message && typeof message === "object" ? message : {};
    const inner =
      event.message && typeof event.message === "object" ? event.message : event;
    return this.send({
      space: event.space ?? inner.space,
      channel: event.channel ?? inner.channel,
      thread: event.thread ?? inner.thread,
      text,
      replyTo: inner.id ?? inner.message_id,
    });
  }

  react({ space, channel, messageId, emoji } = {}) {
    return this._request("react", {
      space,
      channel,
      message_id: messageId,
      emoji,
    });
  }

  createThread({ space, channel, title, anchor, text } = {}) {
    return this._request("create_thread", {
      space,
      channel,
      title,
      anchor: anchor ?? undefined,
      text,
    });
  }

  timeout({ space, account, seconds, reason } = {}) {
    return this._request("timeout", {
      space,
      account,
      seconds,
      reason: reason ?? undefined,
    });
  }

  kick({ space, account, reason } = {}) {
    return this._request("kick", {
      space,
      account,
      reason: reason ?? undefined,
    });
  }

  ban({ space, account, reason } = {}) {
    return this._request("ban", {
      space,
      account,
      reason: reason ?? undefined,
    });
  }

  registerCommands(commands) {
    return this._request("register_commands", { commands });
  }

  setProfile({ name, about } = {}) {
    return this._request("set_profile", {
      name: name ?? undefined,
      about: about ?? undefined,
    });
  }

  listMembers({ space, after, limit } = {}) {
    return this._request("list_members", {
      space,
      after: after ?? undefined,
      limit: limit ?? undefined,
    });
  }

  // One member of a Space now: name, owner and admin flags, role ids; `not_found` for none.
  getMember({ space, account } = {}) {
    return this._request("get_member", { space, account });
  }

  getMessage({ space, channel, messageId } = {}) {
    return this._request("get_message", {
      space,
      channel,
      message_id: messageId,
    });
  }

  // Post a Yapp into a channel: a catalog id, or `package:<path to a .xdc>`
  // inside the bot's own package folder.
  sendYapp({ space, channel, yapp, title } = {}) {
    return this._request("send_yapp", {
      space,
      channel,
      yapp,
      title: title ?? undefined,
    });
  }

  // Write one update into a Yapp as the bot.
  updateYapp(instance, payload) {
    return this._request("update_yapp", { instance, payload });
  }

  // Create a native poll (2 to 10 options, `multi` allows more than one choice).
  sendPoll({ space, channel, question, options, duration_s, multi } = {}) {
    return this._request("send_poll", {
      space,
      channel,
      question,
      options,
      duration_s,
      multi: multi ?? undefined,
    });
  }

  // Replace this script's event filter; no fields means everything again.
  subscribe({ channels, events } = {}) {
    return this._request("subscribe", {
      channels: channels ?? undefined,
      events: events ?? undefined,
    });
  }

  // One Yapp's updates, dispatched on `payload.type`, and its host methods.
  yapp(instance) {
    const handle = {
      on: (type, handler) => {
        if (typeof type !== "string" || type.length === 0) {
          throw new BotError("invalid", "a Yapp update type is required");
        }
        if (typeof handler !== "function") {
          throw new BotError("invalid", "a Yapp handler must be a function");
        }
        const byType = this._yappHandlers.get(instance) || new Map();
        const handlers = byType.get(type) || [];
        handlers.push(handler);
        byType.set(type, handlers);
        this._yappHandlers.set(instance, byType);
        return handle;
      },
      // Answers `webxdc.host.call(method, params)` for this instance.
      handle: (method, handler, { roles, params, cooldownMs } = {}) => {
        if (typeof method !== "string" || method.length === 0) {
          throw new BotError("invalid", "a Yapp method is required");
        }
        if (typeof handler !== "function") {
          throw new BotError("invalid", "a Yapp method handler must be a function");
        }
        const byMethod = this._methodHandlers.get(instance) || new Map();
        byMethod.set(method, handler);
        this._methodHandlers.set(instance, byMethod);
        this._methodDeclarations = this._methodDeclarations.filter(
          (declaration) =>
            !(declaration.instance === instance && declaration.method === method)
        );
        const declaration = {
          instance,
          method,
          roles: roles ?? undefined,
          params: params ?? undefined,
          cooldown_ms: cooldownMs ?? undefined,
        };
        this._methodDeclarations.push(declaration);
        this._declare();
        return handle;
      },
    };
    return handle;
  }

  // Handles a component whose custom id starts with `prefix`.
  onComponent(prefix, handler) {
    if (typeof prefix !== "string" || prefix.length === 0) {
      throw new BotError("invalid", "a custom-id prefix is required");
    }
    if (typeof handler !== "function") {
      throw new BotError("invalid", "a component handler must be a function");
    }
    const handlers = this._componentHandlers.get(prefix) || [];
    handlers.push(handler);
    this._componentHandlers.set(prefix, handlers);
    this._declare();
    return this;
  }

  // True the first time this call id is seen within the last 1024, false after.
  dedupe(callId) {
    if (typeof callId !== "string" || callId.length === 0) return false;
    if (this._dedupe.has(callId)) {
      this._dedupe.delete(callId);
      this._dedupe.add(callId);
      return false;
    }
    this._dedupe.add(callId);
    if (this._dedupe.size > DEDUPE_CAPACITY) {
      this._dedupe.delete(this._dedupe.values().next().value);
    }
    return true;
  }

  // The bot host's counters: interactions received, delivered, answered, timed out, refused
  // and per method.
  status() {
    return this._request("status", {});
  }

  // Schedules `run` at runtime: `spec` is "5m", "0 9 * * *" or {every|cron, tz, missed}. The
  // host keeps the job across restarts; after a restart its ticks reach `run` again only
  // once this is called again (until then they reach `bot.on("tick")`).
  cron(name, spec, run) {
    if (typeof run !== "function") {
      return Promise.reject(new BotError("invalid", `job ${name} needs a run function`));
    }
    let fields;
    try {
      fields = cronFields(name, spec);
    } catch (error) {
      return Promise.reject(error);
    }
    return this._request("schedule_set", fields).then((result) => {
      this._crons.set(name, { fields, run, declared: false });
      return result;
    });
  }

  // Removes a scheduled job; resolves with `{removed}`.
  removeCron(name) {
    this._crons.delete(name);
    return this._request("schedule_remove", { name });
  }

  // The host's scheduled jobs: `{jobs: [{name, every|cron, tz, missed, next_ms, last_run_ms,
  // last_result, running}], max_jobs}`.
  crons() {
    return this._request("schedule_list", {});
  }

  _hasDeclaredCrons() {
    return [...this._crons.values()].some((job) => job.declared);
  }

  // Declares the jobs given to `createBot`, replacing what an earlier run declared.
  _declareCrons() {
    const jobs = [...this._crons.values()]
      .filter((job) => job.declared)
      .map((job) => job.fields);
    this._request("schedule_declare", { jobs }).catch((error) => {
      this._log(`could not declare scheduled jobs: ${errorSummary(error)}`);
    });
  }

  // Runs a tick's handlers (its job's `run` and `bot.on("tick")`), then answers the host so
  // the job may run again. A handler that fails is logged and reported; the bot goes on.
  async _dispatchTick(event) {
    const handlers = [];
    const job = this._crons.get(event.name);
    if (job) handlers.push(job.run);
    handlers.push(...(this._handlers.get("tick") || []));
    let error = handlers.length === 0 ? "no_handler" : null;
    const results = await Promise.allSettled(
      handlers.map(async (handler) => handler(event))
    );
    for (const result of results) {
      if (result.status === "rejected") {
        error = errorSummary(result.reason);
        this._log(`job ${String(event.name)} failed: ${error}`);
      }
    }
    if (error === "no_handler") this._log(`tick for ${String(event.name)} has no handler`);
    this._request("tick_done", {
      name: event.name,
      tick: event.tick,
      ok: error === null,
      error: error ?? undefined,
    }).catch(() => {});
  }

  // A graceful stop: the `stop` handlers get the grace the host gives, then the bot exits.
  async _handleStop(event) {
    if (this._stopping) return;
    this._stopping = true;
    const handlers = (this._handlers.get("stop") || []).slice();
    const grace = Number.isFinite(event.grace_ms) ? event.grace_ms : 3000;
    let timer;
    const timeout = new Promise((resolve) => {
      timer = setTimeout(resolve, Math.max(0, grace - 250));
    });
    const work = Promise.allSettled(
      handlers.map(async (handler) => handler(event))
    ).then((results) => {
      for (const result of results) {
        if (result.status === "rejected") {
          this._log(`handler for stop failed: ${errorSummary(result.reason)}`);
        }
      }
    });
    await Promise.race([work, timeout]);
    clearTimeout(timer);
    // Let what the handlers wrote reach the server first.
    try {
      this._output.write("", () => process.exit(0));
    } catch {
      process.exit(0);
    }
  }

  // Tells the host what this script registered; called on every change.
  _declare() {
    this._request("declare_host", {
      components: [...this._componentHandlers.keys()],
      yapp: this._methodDeclarations,
    }).catch((error) => {
      this._log(`could not declare handlers: ${errorSummary(error)}`);
    });
  }

  _dispatchInteraction(event) {
    const interaction = new Interaction(this, event);
    if (event.kind === "yapp_call" && !safePayload(event.params)) {
      this._log("ignored a Yapp call whose params are not plain data");
      interaction.error("invalid_params").catch(() => {});
      return;
    }
    const handlers = [];
    if (event.kind === "component") {
      for (const [prefix, registered] of this._componentHandlers) {
        const customId = event.custom_id;
        if (typeof customId === "string" && customId.startsWith(prefix)) {
          handlers.push(...registered);
        }
      }
    } else if (event.kind === "yapp_call") {
      const handler = this._methodHandlers.get(event.instance)?.get(event.method);
      if (handler) handlers.push(handler);
    }
    handlers.push(...(this._handlers.get("interaction") || []));

    if (handlers.length === 0) {
      this._log(`interaction ${event.kind} reached no registered handler`);
      interaction.error("unknown_method").catch(() => {});
      return;
    }
    for (const handler of handlers.slice()) {
      try {
        const result = handler(interaction);
        if (result && typeof result.then === "function") {
          result.catch((error) => {
            this._log(`interaction handler failed: ${errorSummary(error)}`);
            interaction.error("internal").catch(() => {});
          });
        }
      } catch (error) {
        this._log(`interaction handler failed: ${errorSummary(error)}`);
        interaction.error("internal").catch(() => {});
      }
    }
  }

  _interactionReply(interaction, answer) {
    return this._request("interaction_reply", {
      space: interaction.space,
      sender: interaction.sender,
      call_id: interaction.callId,
      ...answer,
    });
  }

  _dispatchYapp(event) {
    const instance = event.instance;
    if (typeof instance !== "string" || instance.length === 0) return;
    const payload = event.payload;
    if (!safePayload(payload)) {
      this._log("ignored a Yapp payload that is not plain data");
      return;
    }
    if (!payload || typeof payload !== "object" || Array.isArray(payload)) return;
    const type = payload.type;
    if (typeof type !== "string" || type.length === 0) return;
    const byType = this._yappHandlers.get(instance);
    const handlers = byType && byType.get(type);
    if (!handlers) return;

    for (const handler of handlers.slice()) {
      try {
        const result = handler(payload, event);
        if (result && typeof result.then === "function") {
          result.catch((error) => {
            this._log(`Yapp handler for ${type} failed: ${errorSummary(error)}`);
          });
        }
      } catch (error) {
        this._log(`Yapp handler for ${type} failed: ${errorSummary(error)}`);
      }
    }
  }

  _request(type, fields) {
    if (this._closed) {
      return Promise.reject(
        new BotError("connection_closed", "the server closed its end of the pipe")
      );
    }

    const id = String(this._nextId++);
    const request = { v: 1, type, ...fields, id };

    let line;
    try {
      line = JSON.stringify(request);
    } catch (error) {
      return Promise.reject(
        new BotError("invalid", `request is not JSON-serializable: ${error.message}`)
      );
    }

    const bytes = Buffer.byteLength(line, "utf8");
    if (bytes > MAX_LINE_BYTES) {
      return Promise.reject(
        new BotError(
          "line_too_large",
          `request is ${bytes} bytes; a protocol line may be at most ${MAX_LINE_BYTES}`
        )
      );
    }

    return new Promise((resolve, reject) => {
      this._pending.set(id, { resolve, reject });
      try {
        this._output.write(`${line}\n`);
      } catch (error) {
        this._pending.delete(id);
        reject(new BotError("internal", `could not write to the server: ${error.message}`));
      }
    });
  }

  _handleLine(raw) {
    if (Buffer.byteLength(raw, "utf8") > MAX_LINE_BYTES) {
      this._log("ignored an input line past the 256 KiB limit");
      return;
    }

    const line = raw.trim();
    if (!line) return;

    let message;
    try {
      message = JSON.parse(line);
    } catch {
      this._log("ignored a line that was not valid JSON");
      return;
    }

    if (!message || typeof message !== "object" || Array.isArray(message)) return;
    if (message.v !== undefined && message.v !== 1) {
      this._log(`ignored protocol version ${String(message.v)}`);
      return;
    }

    switch (message.type) {
      case "ping":
        this._writeControl({ v: 1, type: "pong", t: message.t ?? 0 });
        return;
      case "hello":
        this.hello = message;
        this.name = message.bot ?? null;
        this.account = message.account ?? null;
        this.spaces = Array.isArray(message.spaces) ? message.spaces : [];
        this._emit("hello", message);
        // Declared jobs replace the ones an earlier run declared (the hello counts those).
        if (this._hasDeclaredCrons() || message.declared_crons > 0) this._declareCrons();
        // The host forgets declarations when a script starts; register them again.
        if (this._componentHandlers.size > 0 || this._methodDeclarations.length > 0) {
          this._declare();
        }
        return;
      case "reply":
        this._handleReply(message);
        return;
      case "event":
        if (typeof message.event === "string" && message.event) {
          if (message.event === "interaction") {
            this._dispatchInteraction(message);
            return;
          }
          if (message.event === "tick") {
            this._dispatchTick(message);
            return;
          }
          if (message.event === "stop") {
            this._handleStop(message);
            return;
          }
          this._emit(message.event, message);
          if (message.event === "message_created") this._emit("message", message);
          if (message.event === "yapp_update") this._dispatchYapp(message);
        }
        return;
      default:
        this._log(`ignored unknown message type ${String(message.type)}`);
    }
  }

  _handleReply(message) {
    const pending = this._pending.get(message.id);
    if (!pending) return;

    this._pending.delete(message.id);
    if (message.ok === true) {
      pending.resolve(message.result);
    } else {
      const code = message.error || "internal";
      pending.reject(new BotError(code, message.message || code, message));
    }
  }

  _emit(eventName, event) {
    const handlers = this._handlers.get(eventName);
    if (!handlers) return;

    for (const handler of handlers.slice()) {
      try {
        const result = handler(event);
        if (result && typeof result.then === "function") {
          result.catch((error) => {
            this._log(`handler for ${eventName} failed: ${errorSummary(error)}`);
          });
        }
      } catch (error) {
        this._log(`handler for ${eventName} failed: ${errorSummary(error)}`);
      }
    }
  }

  _writeControl(message) {
    let line;
    try {
      line = JSON.stringify(message);
    } catch {
      return;
    }
    if (Buffer.byteLength(line, "utf8") > MAX_LINE_BYTES) return;
    try {
      this._output.write(`${line}\n`);
    } catch {
      // The server is gone; nothing useful is left to do.
    }
  }

  _handleClose() {
    if (this._closed) return;
    this._closed = true;
    for (const pending of this._pending.values()) {
      pending.reject(
        new BotError("connection_closed", "the server closed before sending a reply")
      );
    }
    this._pending.clear();
    // The server stopped this bot: end now, even with timers or sockets still open, so a
    // stopped bot never lingers.
    process.exit(0);
  }

  _log(text) {
    try {
      process.stderr.write(`[yappers-bot] ${text}\n`);
    } catch {
      // Logging must never take the bot down.
    }
  }
}

// One verified interaction: a button press, a select choice or a Yapp host call.
class Interaction {
  constructor(bot, event) {
    this._bot = bot;
    this.event = event;
    this.kind = event.kind;
    this.space = event.space;
    this.channel = event.channel;
    this.callId = event.call_id;
    this.sender = event.sender;
    this.senderAddr = event.sender_addr;
    this.senderDevice = event.sender_device;
    this.roles = Array.isArray(event.roles) ? event.roles : [];
    this.message = event.message;
    this.customId = event.custom_id;
    this.values = event.values;
    this.instance = event.instance;
    this.method = event.method;
    this.params = event.params;
  }

  // Takes the interaction; answer through an edit or a reply if there is one.
  ack() {
    return this._bot._interactionReply(this, { ack: true });
  }

  // A message only the caller sees: `{ephemeral: "text"}` or
  // `{ephemeral: {text, embeds}}`.
  reply({ ephemeral } = {}) {
    if (ephemeral === undefined) return this.ack();
    const value =
      typeof ephemeral === "string" ? { text: ephemeral } : ephemeral;
    return this._bot._interactionReply(this, { ephemeral: value });
  }

  // A Yapp call's result (a plain JSON value, at most 64 KiB).
  result(value) {
    return this._bot._interactionReply(this, { result: value });
  }

  // One code of the closed set.
  error(code) {
    return this._bot._interactionReply(this, { error: code });
  }
}

export default createBot;
