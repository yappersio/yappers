#!/usr/bin/env node
// A small MCP client over streamable HTTP with the bot's bearer token, for the end-to-end
// scenario: find a member's newest message containing `--match` in a channel and call
// `run_command` for it. The token comes from the environment, never the command line (which
// other users of the machine can read):
//
//   YAPPERS_MCP_TOKEN=ymcp_... node mcp-run-command.mjs \
//     --url http://127.0.0.1:8765/bots/chess-bot/mcp \
//     --space <id> --channel <id> --match "open a chess game" --command "/chess <account id>" \
//     [--expect ok|already_ran|<code>]
//
// Prints the tool's structured result; exits 1 when it differs from `--expect` (default ok).

export class McpHttp {
  constructor(url, token) {
    this.url = url;
    this.token = token;
    this.session = null;
    this.id = 0;
  }

  async post(body) {
    const headers = {
      "content-type": "application/json",
      accept: "application/json, text/event-stream",
      authorization: `Bearer ${this.token}`,
    };
    if (this.session) headers["mcp-session-id"] = this.session;
    const response = await fetch(this.url, { method: "POST", headers, body: JSON.stringify(body) });
    if (!response.ok && response.status !== 202) {
      throw new Error(`HTTP ${response.status}: ${await response.text()}`);
    }
    this.session = response.headers.get("mcp-session-id") ?? this.session;
    const text = await response.text();
    if (!("id" in body)) return null;
    return McpHttp.answer(text, body.id);
  }

  /** The JSON-RPC answer with `id` in a JSON body or an SSE stream. */
  static answer(text, id) {
    const candidates = text.trim().startsWith("{")
      ? [text]
      : text.split(/\r?\n/).filter((line) => line.startsWith("data:")).map((line) => line.slice(5).trim());
    for (const candidate of candidates) {
      if (!candidate) continue;
      const message = JSON.parse(candidate);
      if (message.id === id) {
        if (message.error) throw new Error(`MCP error ${message.error.code}: ${message.error.message}`);
        return message.result;
      }
    }
    throw new Error(`no answer for request ${id}`);
  }

  async initialize() {
    await this.post({
      jsonrpc: "2.0",
      id: ++this.id,
      method: "initialize",
      params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "spacecoin-e2e", version: "1" } },
    });
    await this.post({ jsonrpc: "2.0", method: "notifications/initialized" });
  }

  /** `{ok, value}` for a tool result, `{ok: false, value}` for a refused one (isError). */
  async tool(name, args) {
    const result = await this.post({ jsonrpc: "2.0", id: ++this.id, method: "tools/call", params: { name, arguments: args } });
    return { ok: result.isError !== true, value: result.structuredContent ?? result.content };
  }
}

/** Untrusted text of a message field: the envelope's text, or the plain value. */
export function plain(value) {
  return typeof value === "string" ? value : value?.untrusted?.text ?? "";
}

function args(argv) {
  const out = {};
  for (let index = 0; index < argv.length; index += 2) out[argv[index].replace(/^--/, "")] = argv[index + 1];
  return out;
}

export async function main(argv, env = process.env, out = process.stdout) {
  const options = args(argv);
  if ("token" in options) throw new Error("pass the token in YAPPERS_MCP_TOKEN, not --token");
  const token = env.YAPPERS_MCP_TOKEN;
  if (!token) throw new Error("YAPPERS_MCP_TOKEN is required");
  for (const required of ["url", "space", "channel", "match", "command"]) {
    if (!options[required]) throw new Error(`--${required} is required`);
  }
  const client = new McpHttp(options.url, token);
  await client.initialize();
  const read = await client.tool("read_messages", { space: options.space, channel: options.channel, limit: 50 });
  if (!read.ok) throw new Error(`read_messages refused: ${JSON.stringify(read.value)}`);
  const asking = (read.value.messages ?? []).find((message) => plain(message.text).includes(options.match));
  if (!asking) throw new Error(`no message contains ${JSON.stringify(options.match)}`);
  const ran = await client.tool("run_command", {
    space: options.space,
    channel: options.channel,
    message_id: asking.id,
    command: options.command,
  });
  out.write(`${JSON.stringify({ message_id: asking.id, ...ran })}\n`);
  const expect = options.expect ?? "ok";
  const got = ran.ok ? "ok" : ran.value?.code;
  return got === expect ? 0 : 1;
}

if (process.argv[1]?.endsWith("mcp-run-command.mjs")) {
  main(process.argv.slice(2)).then(
    (code) => process.exit(code),
    (error) => {
      process.stderr.write(`${error.message}\n`);
      process.exit(2);
    }
  );
}
