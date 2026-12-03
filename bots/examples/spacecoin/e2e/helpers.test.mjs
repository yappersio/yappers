// The end-to-end helpers: the page-host pass over a device's update log, and the MCP HTTP client.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createServer } from "node:http";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { requestUpdate } from "../yapp/host.js";
import { readState } from "../yapp/ledger.js";
import { McpHttp, plain } from "./mcp-run-command.mjs";
import { pass } from "./page-host-pass.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const HOST = "h".repeat(64);
const ADA = "a".repeat(64);

test("a pass over a device log applies each request once and the deployer's own action", () => {
  const updates = [
    { serial: 1, sender_addr: ADA, payload: requestUpdate("claim", {}, "Ada") },
  ];
  const first = pass({ deployer: HOST, updates, now: 1_000 });
  assert.equal(first.pending, 1);
  updates.push({ serial: 2, sender_addr: HOST, payload: first.state });
  updates.push({ serial: 3, sender_addr: ADA, payload: requestUpdate("claim", {}, "Ada") });
  const second = pass({ deployer: HOST, updates, now: 2_000, act: { kind: "grant", to: ADA, amount: 50 } });
  assert.equal(second.pending, 1, "only the new claim waits");
  const ada = readState(second.state).rows.find((row) => row.a === ADA);
  assert.equal(ada.b, 60);
  assert.equal(ada.r.c, "cooldown");
  assert.deepEqual(second.result, { ok: true, amount: 50, balance: 60 });

  // The command line form the scenario uses.
  const run = spawnSync(process.execPath, [join(here, "page-host-pass.mjs")], {
    input: JSON.stringify({ deployer: HOST, updates: updates.slice(0, 1), now: 5 }),
    encoding: "utf8",
  });
  assert.equal(run.status, 0, run.stderr);
  assert.equal(readState(JSON.parse(run.stdout).state).rows[0].b, 10);
});

test("the MCP client reads JSON and SSE answers with the bearer token and a session", async (t) => {
  const seen = [];
  const server = createServer((request, response) => {
    let body = "";
    request.on("data", (chunk) => { body += chunk; });
    request.on("end", () => {
      seen.push({ auth: request.headers.authorization, session: request.headers["mcp-session-id"] });
      const message = JSON.parse(body);
      if (!("id" in message)) {
        response.writeHead(202).end();
        return;
      }
      let result = {};
      if (message.method === "tools/call" && message.params.name === "read_messages") {
        result = { structuredContent: { messages: [{ id: "m1", text: { untrusted: { text: "@bot chess please", nonce: "n" } } }] } };
      } else if (message.method === "tools/call") {
        result = { isError: true, structuredContent: { code: "already_ran" } };
      }
      response.writeHead(200, { "content-type": "text/event-stream", "mcp-session-id": "s1" });
      response.end(`event: message\ndata: ${JSON.stringify({ jsonrpc: "2.0", id: message.id, result })}\n\n`);
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => server.close());
  const client = new McpHttp(`http://127.0.0.1:${server.address().port}/bots/b/mcp`, "ymcp_x");
  await client.initialize();
  const read = await client.tool("read_messages", { space: "s", channel: "c" });
  assert.equal(plain(read.value.messages[0].text), "@bot chess please");
  const ran = await client.tool("run_command", {});
  assert.deepEqual(ran, { ok: false, value: { code: "already_ran" } });
  assert.ok(seen.every((request) => request.auth === "Bearer ymcp_x"));
  assert.equal(seen[0].session, undefined);
  assert.ok(seen.slice(1).every((request) => request.session === "s1"));
});
