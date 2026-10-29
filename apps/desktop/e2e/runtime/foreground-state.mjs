import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

/** Read-only Windows probe; callers sample once after focus, never in a poll loop. */
export function readForegroundWindow() {
  if (process.platform !== "win32") return null;
  const script = fileURLToPath(new URL("./foreground-state.ps1", import.meta.url));
  const result = spawnSync(
    "powershell.exe",
    ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", script],
    { encoding: "utf8", windowsHide: true, timeout: 10_000 },
  );
  assert.equal(result.status, 0, `cannot read foreground window: ${result.stderr}`);
  return JSON.parse(result.stdout);
}
