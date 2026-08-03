import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const helper = path.resolve(here, "..", "..", "..", "..", "scripts", "linux-vault-baseline.py");
const LOCATOR = /^[0-9a-f]{32}$/u;
const guards = new WeakMap();

export async function captureLinuxVaultBaseline() {
  if (process.platform !== "linux") return null;
  const { child, output, stderr } = await startGuard();
  const baseline = JSON.parse(output);
  assert.ok(Array.isArray(baseline), "Linux vault baseline was not an array");
  assert.ok(baseline.every((value) => typeof value === "string" && LOCATOR.test(value)));
  assert.equal(new Set(baseline).size, baseline.length, "Linux vault baseline contains duplicates");
  guards.set(baseline, { child, stderr });
  return baseline;
}

export async function restoreLinuxVaultBaseline(baseline, dataDirs) {
  if (process.platform !== "linux") return;
  assert.ok(Array.isArray(baseline), "Linux vault baseline is required");
  assert.ok(Array.isArray(dataDirs), "Linux vault data directories are required");
  const guard = guards.get(baseline);
  assert.ok(guard, "Linux vault baseline guard is unavailable");
  guards.delete(baseline);
  guard.child.stdin.end(`${JSON.stringify({ data_dirs: dataDirs })}\n`);
  const code = await new Promise((resolve, reject) => {
    guard.child.once("error", reject);
    guard.child.once("close", resolve);
  });
  if (code !== 0) {
    throw new Error(Buffer.concat(guard.stderr).toString("utf8").trim() || "Linux vault guard failed");
  }
}

function startGuard() {
  return new Promise((resolve, reject) => {
    const child = spawn("python3", [helper, "guard"], {
      stdio: ["pipe", "pipe", "pipe"],
      windowsHide: true,
    });
    const stdout = [];
    const stderr = [];
    let settled = false;
    child.stdout.on("data", (chunk) => {
      if (settled) return;
      stdout.push(chunk);
      const output = Buffer.concat(stdout);
      if (output.length > 4_096) {
        settled = true;
        child.kill();
        reject(new Error("Linux vault guard output exceeded its bound"));
        return;
      }
      const newline = output.indexOf(0x0a);
      if (newline === -1) return;
      settled = true;
      resolve({ child, output: output.subarray(0, newline).toString("utf8"), stderr });
    });
    child.stderr.on("data", (chunk) => {
      if (Buffer.concat(stderr).length < 4_096) stderr.push(chunk);
    });
    child.once("error", reject);
    child.once("close", (code) => {
      if (!settled) {
        reject(new Error(Buffer.concat(stderr).toString("utf8").trim() || `Linux vault guard exited ${code}`));
      }
    });
  });
}
