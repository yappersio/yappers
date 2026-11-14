import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { access, mkdtemp, readFile, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { startLocalMailbox } from "./local-mailbox.mjs";
import {
  createRuntimeRoot,
  removeRuntimeRoot,
  restartRuntimeMailbox,
  runtimeNetworkEnvironment,
  stopRuntimeMailbox,
} from "./harness.mjs";

for (const scenario of ["ready", "early-exit", "invalid-ready", "timeout"]) {
  test(`mailbox lifecycle: ${scenario}`, async () => {
    const root = await mkdtemp(path.join(os.tmpdir(), "hub-mailbox-test-"));
    const directory = path.join(root, "mailbox");
    const children = [];
    const spawnProcess = (_executable, args, options) => {
      assert.deepEqual(args, ["--serve-local-mailbox", directory]);
      const child = spawn(process.execPath, ["--input-type=module", "-e", `
        import { mkdirSync, writeFileSync } from "node:fs";
        const directory = ${JSON.stringify(directory)};
        mkdirSync(directory, { recursive: true });
        writeFileSync(directory + "/data", "run-owned");
        if (${JSON.stringify(scenario)} === "early-exit") process.exit(2);
        if (${JSON.stringify(scenario)} === "invalid-ready") console.log("invalid");
        if (${JSON.stringify(scenario)} === "ready") console.log(JSON.stringify({
          catalog: ${JSON.stringify(path.join(directory, "catalog.json"))}, hints: "[]"
        }));
        process.stdin.resume();
      `], options);
      children.push(child);
      return child;
    };
    try {
      const started = startLocalMailbox({ directory, executable: "test-host",
        spawnProcess, timeoutMs: scenario === "timeout" ? 500 : 5_000 });
      if (scenario === "ready") {
        const mailbox = await started;
        assert.equal(mailbox.env.HUB_MAILBOX_CATALOG, path.join(directory, "catalog.json"));
        assert.equal(mailbox.env.HUB_SWARM_MAILBOX_ENDPOINT_HINTS, "[]");
        await access(path.join(directory, "data"));
        await mailbox.stop();
        await mailbox.stop();
        await access(path.join(directory, "data"));
        const restarted = await mailbox.restart();
        assert.deepEqual(restarted, mailbox.env);
        assert.equal(children.length, 2);
        await mailbox.stop();
      } else {
        await assert.rejects(started);
      }
      assert.ok(children.every((child) => child.exitCode !== null || child.signalCode !== null));
      await rm(root, { recursive: true, force: true });
      await assert.rejects(access(directory), { code: "ENOENT" });
    } finally {
      for (const child of children) child.kill();
      await rm(root, { recursive: true, force: true });
    }
  });
}

test("run shares one real local pair; public mode starts none; failure cleanup removes data", {
  skip: !process.env.HUB_SWARM_EXE && "set HUB_SWARM_EXE to run the headless host integration",
}, async () => {
  const owner = await createRuntimeRoot("hub-mailbox-integration-");
  try {
    assert.deepEqual(await runtimeNetworkEnvironment(owner, "public"), {});
    await assert.rejects(access(path.join(owner.path, "mailbox")), { code: "ENOENT" });
    const environments = await Promise.all(Array.from({ length: 5 }, () =>
      runtimeNetworkEnvironment(owner, "local")));
    for (const env of environments) assert.deepEqual(env, environments[0]);
    const env = environments[0];
    const catalog = JSON.parse(await readFile(env.HUB_MAILBOX_CATALOG, "utf8"));
    assert.equal(catalog.length, 2);
    assert.equal(JSON.parse(env.HUB_SWARM_MAILBOX_ENDPOINT_HINTS).length, 2);
    assert.equal(env.HUB_NETWORK_LOCAL_ONLY, "1");
    await stopRuntimeMailbox(owner);
    const restarted = await restartRuntimeMailbox(owner);
    assert.deepEqual(restarted, {
      HUB_MAILBOX_CATALOG: env.HUB_MAILBOX_CATALOG,
      HUB_SWARM_MAILBOX_ENDPOINT_HINTS: env.HUB_SWARM_MAILBOX_ENDPOINT_HINTS,
    });
    await assert.rejects(async () => {
      try { throw new Error("client setup failed"); }
      finally { await removeRuntimeRoot(owner); }
    }, /client setup failed/u);
    await assert.rejects(access(owner.path), { code: "ENOENT" });
  } catch (error) {
    await removeRuntimeRoot(owner).catch(() => {});
    throw error;
  }
});
