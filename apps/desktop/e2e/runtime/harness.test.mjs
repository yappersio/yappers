import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";

import {
  assertBytesAbsentFromDirectory,
  assertSafeRuntimeRoot,
  assertLoopbackPortOwnedByJob,
  createRuntimeRoot,
  isUnknownCommand,
  launchOwnedProcess,
  nullOnRetryableFailure,
  pollUntil,
  PollDeadlineError,
  prepareRuntimeClients,
  removeRuntimeRoot,
  rethrowIfOperationTimeout,
  RuntimeOperationTimeoutError,
  stopDesktopClient,
  terminateOwnedProcess,
  waitForReload,
  withTimeout,
} from "./harness.mjs";

// RG-a: only Tauri's own `Command <name> not found` means the command is absent.
{
  const unknown = "Command definitely_not_a_command_xyz not found";
  assert.equal(
    isUnknownCommand({ ok: false, answer: unknown }, "definitely_not_a_command_xyz"),
    true,
    "the host's real unknown-command answer was not recognised",
  );
  assert.equal(
    isUnknownCommand({ ok: false, answer: "peer not found" }, "signature"),
    false,
    "a peer-not-found refusal was taken as a missing command",
  );
  assert.equal(
    isUnknownCommand({ ok: false, answer: "conversation not found" }, "get_conversation_page"),
    false,
    "a conversation-not-found refusal was taken as a missing command",
  );
  assert.equal(
    isUnknownCommand({ ok: false, code: "not_found", answer: unknown }, "definitely_not_a_command_xyz"),
    false,
    "an error with a code was taken as a missing command",
  );
  assert.equal(
    isUnknownCommand({ ok: false, answer: "Command another_command not found" }, "definitely_not_a_command_xyz"),
    false,
    "another command's answer was taken as this command's absence",
  );
}

// H2: a fake page proves the old-document check and the probe re-install without a client.
{
  let reads = 0;
  let bound = 0;
  let probes = 0;
  const fakeApp = {
    label: "fake reload",
    page: {
      async evaluate(operation) {
        const source = String(operation);
        if (source.includes("timeOrigin")) {
          reads += 1;
          return reads === 1 ? 100 : 200;
        }
        if (source.includes("accounts_bind_ui")) {
          bound += 1;
          return true;
        }
        return true;
      },
    },
    browser: {
      async installPageErrorProbe() {
        probes += 1;
      },
    },
  };
  await waitForReload(fakeApp, async () => {}, { timeoutMs: 2_000 });
  assert.ok(bound > 0, "the new document never bound");
  assert.equal(probes, 1, "the page-error probe was not re-installed");
}

const owner = await createRuntimeRoot("hub-runtime-harness-test-");
const root = owner.path;
let child = null;

try {
  const clients = await prepareRuntimeClients(owner, ["a1", "a2", "b1", "c1"]);
  assert.equal(clients.length, 4);
  assert.equal(new Set(clients.map((client) => client.dataDir)).size, 4);
  assert.equal(new Set(clients.map((client) => client.webviewDir)).size, 4);
  assert.notEqual(clients[0].dataDir, clients[0].webviewDir);
  await assert.rejects(
    prepareRuntimeClients(owner, ["a1", "b1"]),
    /requires 3-5 clients/u,
  );
  await assert.rejects(
    prepareRuntimeClients(owner, ["a1", "a1", "b1"]),
    /ids must be unique/u,
  );
  await assert.rejects(
    withTimeout(new Promise(() => {}), 10, "operation timed out"),
    (error) =>
      error instanceof RuntimeOperationTimeoutError && error.message === "operation timed out",
  );
  assert.equal(await withTimeout(Promise.resolve("ready"), 1_000, "unexpected timeout"), "ready");
  await assert.rejects(
    pollUntil(() => new Promise(() => {}), {
      message: "poll operation timed out",
      timeoutMs: 20,
      intervalMs: 1,
    }),
    (error) =>
      error instanceof RuntimeOperationTimeoutError && error.message === "poll operation timed out",
  );
  await assert.rejects(
    pollUntil(() => null, {
      message: "poll deadline exhausted",
      timeoutMs: 20,
      intervalMs: 1,
    }),
    (error) =>
      error instanceof PollDeadlineError && error.message === "poll deadline exhausted",
  );
  const exhaustedRetryable = new Error("exhausted retryable poll operation");
  await assert.rejects(
    pollUntil(() => Promise.reject(exhaustedRetryable), {
      message: "retryable poll deadline",
      timeoutMs: 20,
      intervalMs: 1,
    }),
    (error) => error === exhaustedRetryable,
  );
  let pollAttempts = 0;
  assert.equal(
    await pollUntil(
      () => {
        pollAttempts += 1;
        if (pollAttempts === 1) throw new Error("retryable");
        return pollAttempts >= 3 ? "converged" : null;
      },
      { message: "poll failed", timeoutMs: 1_000, intervalMs: 1 },
    ),
    "converged",
  );
  let timeoutAttempts = 0;
  await assert.rejects(
    pollUntil(
      () => {
        timeoutAttempts += 1;
        throw new RuntimeOperationTimeoutError("terminal IPC timeout");
      },
      { message: "poll failed", timeoutMs: 1_000, intervalMs: 1 },
    ),
    /terminal IPC timeout/u,
  );
  assert.equal(timeoutAttempts, 1);
  let terminalAttempts = 0;
  await assert.rejects(
    pollUntil(
      () => {
        terminalAttempts += 1;
        throw new Error("terminal poll failure");
      },
      {
        message: "poll failed",
        timeoutMs: 1_000,
        intervalMs: 1,
        shouldRetryError: () => false,
      },
    ),
    /terminal poll failure/u,
  );
  assert.equal(terminalAttempts, 1);
  assert.equal(await nullOnRetryableFailure(Promise.reject(new Error("retryable"))), null);
  await assert.rejects(
    nullOnRetryableFailure(Promise.reject(new RuntimeOperationTimeoutError("terminal"))),
    /terminal/u,
  );
  assert.throws(
    () => rethrowIfOperationTimeout(new RuntimeOperationTimeoutError("history timeout")),
    /history timeout/u,
  );
  assert.doesNotThrow(() => rethrowIfOperationTimeout(new Error("retryable query")));
  assert.throws(() => assertSafeRuntimeRoot(os.tmpdir()), /cannot be the system temp root/u);

  const secretScanRoot = path.join(root, "secret-scan");
  await (await import("node:fs/promises")).mkdir(secretScanRoot);
  await (await import("node:fs/promises")).writeFile(path.join(secretScanRoot, "probe.bin"), "clean");
  for (const code of ["EBUSY", "EPERM"]) {
    let reads = 0;
    let delays = 0;
    await assert.doesNotReject(
      assertBytesAbsentFromDirectory(secretScanRoot, "secret-probe", {
        readFile: async () => {
          reads += 1;
          if (reads <= 2) {
            const error = new Error(code);
            error.code = code;
            throw error;
          }
          return Buffer.from("clean", "utf8");
        },
        delay: async (milliseconds) => {
          assert.equal(milliseconds, 100);
          delays += 1;
        },
      }),
    );
    assert.equal(reads, 3);
    assert.equal(delays, 2);
  }
  await assert.doesNotReject(
    assertBytesAbsentFromDirectory(secretScanRoot, "secret-probe", {
      readFile: async () => {
        const error = new Error("ENOENT");
        error.code = "ENOENT";
        throw error;
      },
    }),
  );
  await assert.rejects(
    assertBytesAbsentFromDirectory(secretScanRoot, "secret-probe", {
      readFile: async () => {
        const error = new Error("EBUSY");
        error.code = "EBUSY";
        throw error;
      },
      delay: async () => undefined,
      maxReadRetries: 1,
    }),
    (error) => error.message === "secret scan read retry exhausted" && !error.message.includes(root),
  );

  const grandchildPidPath = path.join(root, "grandchild.pid");
  const parentScript = [
    'const { spawn } = require("node:child_process");',
    'const { writeFileSync } = require("node:fs");',
    'const { createServer } = require("node:net");',
    'const child = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore", windowsHide: true });',
    `createServer().listen(0, "127.0.0.1", function () { writeFileSync(${JSON.stringify(grandchildPidPath)}, JSON.stringify({ grandchildPid: child.pid, port: this.address().port })); });`,
  ].join(" ");
  const owned = await launchOwnedProcess({
    executable: process.execPath,
    argv: ["-e", parentScript],
  });
  child = owned.child;
  assert.ok(owned.appPid > 0);
  const listener = JSON.parse(await waitForFile(grandchildPidPath));
  const grandchildPid = listener.grandchildPid;
  assert.ok(Number.isInteger(grandchildPid) && grandchildPid > 0);
  const ownershipTarget = process.platform === "linux" ? owned.appPid : owned.jobName;
  assertLoopbackPortOwnedByJob(listener.port, ownershipTarget);
  assert.throws(
    () =>
      assertLoopbackPortOwnedByJob(
        listener.port,
        process.platform === "linux" ? process.pid : "HubRuntime-not-owned",
      ),
    /ownership failed/u,
  );
  await stopDesktopClient({ child, appPid: owned.appPid, client: clients[0], label: "ownership probe" });
  await terminateOwnedProcess(child, "ownership probe");
  assert.ok(child.exitCode !== null || child.signalCode !== null);
  await assertProcessGone(owned.appPid);
  await assertProcessGone(grandchildPid);

  process.stdout.write("Runtime harness self-test passed\n");
} finally {
  if (child !== null) {
    await terminateOwnedProcess(child, "ownership probe cleanup").catch(() => undefined);
  }
  await removeRuntimeRoot(owner);
}

async function waitForFile(file) {
  const deadline = Date.now() + 5_000;
  while (Date.now() < deadline) {
    try {
      return await readFile(file, "utf8");
    } catch (error) {
      if (error?.code !== "ENOENT") throw error;
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(`timed out waiting for ${file}`);
}

async function assertProcessGone(pid) {
  const deadline = Date.now() + 5_000;
  while (Date.now() < deadline) {
    try {
      process.kill(pid, 0);
    } catch (error) {
      if (error?.code === "ESRCH") return;
      throw error;
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  assert.fail(`owned job process ${pid} is still running`);
}
