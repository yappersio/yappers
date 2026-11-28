// A small, dependency-free SDK for yappers-server bots.
// The server speaks one JSON object per line over stdin and stdout.

import { createInterface } from "node:readline";

export const MAX_LINE_BYTES = 256 * 1024;

const EVENT_ALIASES = {
  message: "message_created",
};

const FORBIDDEN_KEYS = new Set(["__proto__", "constructor", "prototype"]);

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

export function createBot() {
  return new Bot(process.stdin, process.stdout);
}

class Bot {
  constructor(input, output) {
    this._input = input;
    this._output = output;
    this._nextId = 1;
    this._pending = new Map();
    this._handlers = new Map();
    // Yapp update handlers: instance -> Map(payload.type -> handlers).
    this._yappHandlers = new Map();
    this._closed = false;
    this.hello = null;
    this.name = null;
    this.account = null;
    this.spaces = [];
    // The bot's own key-value storage on the server: sealed, kept across restarts, 1 MiB.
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

  send({ space, channel, text, thread, replyTo, files, sticker } = {}) {
    return this._request("send_message", {
      space,
      channel,
      thread: thread ?? undefined,
      text,
      reply_to: replyTo ?? undefined,
      files: files ?? undefined,
      sticker: sticker ?? undefined,
    });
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

  // One Yapp's updates, dispatched on `payload.type`.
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
    };
    return handle;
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
            this._log(
              `Yapp handler for ${type} failed: ${error?.stack || String(error)}`
            );
          });
        }
      } catch (error) {
        this._log(`Yapp handler for ${type} failed: ${error?.stack || String(error)}`);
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
        return;
      case "reply":
        this._handleReply(message);
        return;
      case "event":
        if (typeof message.event === "string" && message.event) {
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
            this._log(
              `handler for ${eventName} failed: ${error?.stack || String(error)}`
            );
          });
        }
      } catch (error) {
        this._log(`handler for ${eventName} failed: ${error?.stack || String(error)}`);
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

export default createBot;
