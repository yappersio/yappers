import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { rm } from "node:fs/promises";
import path from "node:path";
import { createInterface } from "node:readline";

// One serve-only swarm process owns both stores. stdin EOF also stops it if Node exits.
export async function startLocalMailbox({ directory, executable, spawnProcess = spawn,
  timeoutMs = 30_000 }) {
  const child = spawnProcess(executable, ["--serve-local-mailbox", directory], {
    stdio: ["pipe", "pipe", "pipe"], windowsHide: true,
  });
  const exited = new Promise((resolve) => {
    child.once("exit", resolve);
    child.once("error", resolve);
  });
  child.stdin.on("error", () => {});
  child.stderr.resume();
  const lines = createInterface({ input: child.stdout });
  let timer;
  const ready = new Promise((resolve, reject) => {
    timer = setTimeout(() => reject(new Error("local mailbox readiness timed out")), timeoutMs);
    lines.once("line", (line) => {
      try {
        const value = JSON.parse(line);
        assert.equal(value.catalog, path.join(directory, "catalog.json"));
        assert.equal(typeof value.hints, "string");
        resolve(value);
      } catch (error) { reject(error); }
    });
    child.once("error", reject);
    child.once("exit", () => reject(new Error("local mailbox exited before ready")));
  });
  const stop = async () => {
    child.stdin.end();
    let deadline;
    try {
      await Promise.race([
        exited,
        new Promise((resolve) => { deadline = setTimeout(() => { child.kill(); resolve(); }, 10_000); }),
      ]);
      await exited;
      await rm(directory, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
    } finally { clearTimeout(deadline); }
  };
  try {
    const value = await ready;
    return { env: { HUB_MAILBOX_CATALOG: value.catalog,
      HUB_SWARM_MAILBOX_ENDPOINT_HINTS: value.hints }, stop };
  } catch (error) {
    await stop();
    throw error;
  } finally {
    clearTimeout(timer);
    lines.close();
    child.stdout.resume();
  }
}
