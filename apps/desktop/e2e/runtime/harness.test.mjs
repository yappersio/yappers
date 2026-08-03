import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";

import {
  assertSafeRuntimeRoot,
  assertLoopbackPortOwnedByJob,
  createRuntimeRoot,
  launchOwnedProcess,
  prepareRuntimeClients,
  removeRuntimeRoot,
  terminateOwnedProcess,
  writeSanitizedEvidence,
} from "./harness.mjs";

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
  assert.throws(() => assertSafeRuntimeRoot(os.tmpdir()), /cannot be the system temp root/u);

  const evidencePath = path.join(root, "evidence", "trace.json");
  await writeSanitizedEvidence(
    evidencePath,
    {
      clients: clients.map(({ clientId, launches }) => ({ clientId, launches })),
      complete: false,
    },
    { secretValues: ["not-present-probe"] },
  );
  assert.deepEqual(JSON.parse(await readFile(evidencePath, "utf8")), {
    clients: [
      { clientId: "a1", launches: 0 },
      { clientId: "a2", launches: 0 },
      { clientId: "b1", launches: 0 },
      { clientId: "c1", launches: 0 },
    ],
    complete: false,
  });
  await assert.rejects(
    writeSanitizedEvidence(
      evidencePath,
      { seedWords: ["never"] },
      { secretValues: ["not-present-probe"] },
    ),
    /secret-bearing/u,
  );
  await assert.rejects(
    writeSanitizedEvidence(
      evidencePath,
      { status: "secret-value" },
      { secretValues: ["secret-value"] },
    ),
    /contains a secret probe/u,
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
  await terminateOwnedProcess(child, "ownership probe");
  await terminateOwnedProcess(child, "ownership probe");
  assert.notEqual(child.signalCode, null);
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
