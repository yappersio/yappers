// The end-to-end helpers: the page-host pass over a device's update log, and the MCP HTTP client.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createServer } from "node:http";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { McpHttp, main, plain } from "./mcp-run-command.mjs";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { hostPass, memberAnswers, memberRequest } from "./spacecoin-cli.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const HOST = "d".repeat(64);
const ADA = "a".repeat(64);

test("the CLI plays the holder and a member over a device log", async () => {
  const dir = mkdtempSync(join(tmpdir(), "spacecoin-e2e-"));
  const ledger = join(dir, "ledger.json");
  const key = join(dir, "ada.key");
  const updates = [];
  const push = (sender, payload) => updates.push({ serial: updates.length + 1, sender_addr: sender, payload });
  // Before the holder announced itself, a member has nothing to seal to.
  await assert.rejects(memberRequest({ key_file: key, kind: "claim", deployer: HOST, updates }), /no holder/);
  const announce = await hostPass({ deployer: HOST, updates, ledger_file: ledger, now: 500 });
  for (const update of announce.updates) push(HOST, update);
  const ask = async () => (await memberRequest({ key_file: key, kind: "claim", name: "Ada", deployer: HOST, updates })).payload;
  push(ADA, await ask());
  const first = await hostPass({ deployer: HOST, updates, ledger_file: ledger, now: 1_000 });
  assert.deepEqual([first.pending, first.role], [1, "host"]);
  for (const update of first.updates) push(HOST, update);
  push(ADA, await ask());
  const second = await hostPass({ deployer: HOST, updates, ledger_file: ledger, now: 2_000 });
  assert.equal(second.pending, 1, "the first claim is not applied again");
  for (const update of second.updates) push(HOST, update);
  const { answers } = await memberAnswers({ key_file: key, self_addr: ADA, deployer: HOST, updates });
  assert.deepEqual(answers.map((answer) => [answer.ok, answer.code, answer.balance]), [[true, "", 10], [false, "cooldown", 10]]);
  // The command line form the scenario uses.
  const run = spawnSync(process.execPath, [join(here, "spacecoin-cli.mjs"), "answers"], {
    input: JSON.stringify({ key_file: key, self_addr: ADA, deployer: HOST, updates }),
    encoding: "utf8",
  });
  assert.equal(run.status, 0, run.stderr);
  assert.equal(JSON.parse(run.stdout).answers.length, 2);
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

test("the run_command client takes its token from YAPPERS_MCP_TOKEN, never argv", async (t) => {
  const seen = [];
  const server = createServer((request, response) => {
    let body = "";
    request.on("data", (chunk) => { body += chunk; });
    request.on("end", () => {
      seen.push(request.headers.authorization);
      const message = JSON.parse(body);
      if (!("id" in message)) return response.writeHead(202).end();
      let result = {};
      if (message.method === "tools/call" && message.params.name === "read_messages") {
        result = { structuredContent: { messages: [{ id: "m1", text: "@bot chess please" }] } };
      } else if (message.method === "tools/call") {
        result = { isError: true, structuredContent: { code: "already_ran" } };
      }
      response.writeHead(200, { "content-type": "application/json" });
      response.end(JSON.stringify({ jsonrpc: "2.0", id: message.id, result }));
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => server.close());
  const argv = ["--url", `http://127.0.0.1:${server.address().port}/mcp`, "--space", "s", "--channel", "c",
    "--match", "chess", "--command", "/chess", "--expect", "already_ran"];
  await assert.rejects(main([...argv, "--token", "ymcp_argv"], { YAPPERS_MCP_TOKEN: "ymcp_env" }), /YAPPERS_MCP_TOKEN/);
  await assert.rejects(main(argv, {}), /YAPPERS_MCP_TOKEN is required/);
  assert.equal(seen.length, 0, "nothing was sent without the env token");
  const printed = [];
  assert.equal(await main(argv, { YAPPERS_MCP_TOKEN: "ymcp_env" }, { write: (line) => printed.push(line) }), 0);
  assert.equal(JSON.parse(printed[0]).message_id, "m1");
  assert.ok(seen.length > 0 && seen.every((auth) => auth === "Bearer ymcp_env"));
});
