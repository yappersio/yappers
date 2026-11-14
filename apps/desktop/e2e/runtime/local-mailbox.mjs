import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import path from "node:path";
import { createInterface } from "node:readline";

// One serve-only swarm process owns both stores. stdin EOF also stops it if Node exits.
// The directory and its ports outlive one process, so stop/start keeps the hints clients
// already hold; the runtime root cleanup removes the directory at the end of the run.
export async function startLocalMailbox({ directory, executable, spawnProcess = spawn,
  timeoutMs = 30_000 }) {
  const mailbox = {
    env: null,
    running: false,
    current: null,
    async start() {
      if (mailbox.running) return mailbox.env;
      const entry = await spawnMailbox({ directory, executable, spawnProcess, timeoutMs });
      mailbox.current = entry;
      mailbox.env = {
        HUB_MAILBOX_CATALOG: path.join(directory, "catalog.json"),
        HUB_SWARM_MAILBOX_ENDPOINT_HINTS: entry.hints,
      };
      mailbox.running = true;
      return mailbox.env;
    },
    async stop() {
      if (!mailbox.running) return;
      const entry = mailbox.current;
      mailbox.running = false;
      mailbox.current = null;
      await stopMailboxProcess(entry);
    },
    async restart() {
      await mailbox.stop();
      return mailbox.start();
    },
  };
  await mailbox.start();
  return mailbox;
}

async function spawnMailbox({ directory, executable, spawnProcess, timeoutMs }) {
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
  try {
    const value = await new Promise((resolve, reject) => {
      timer = setTimeout(() => reject(new Error("local mailbox readiness timed out")), timeoutMs);
      lines.once("line", (line) => {
        try {
          const ready = JSON.parse(line);
          assert.equal(ready.catalog, path.join(directory, "catalog.json"));
          assert.equal(typeof ready.hints, "string");
          resolve(ready);
        } catch (error) { reject(error); }
      });
      child.once("error", reject);
      child.once("exit", () => reject(new Error("local mailbox exited before ready")));
    });
    return { child, exited, hints: value.hints };
  } catch (error) {
    await stopMailboxProcess({ child, exited });
    throw error;
  } finally {
    clearTimeout(timer);
    lines.close();
    child.stdout.resume();
  }
}

async function stopMailboxProcess({ child, exited }) {
  if (child.exitCode !== null || child.signalCode !== null) return;
  child.stdin.end();
  let deadline;
  try {
    await Promise.race([
      exited,
      new Promise((resolve) => {
        deadline = setTimeout(() => { child.kill(); resolve(); }, 10_000);
      }),
    ]);
    await exited;
  } finally { clearTimeout(deadline); }
}
