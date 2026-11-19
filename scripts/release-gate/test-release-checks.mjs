import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync, readdirSync, rmSync } from "node:fs";
import path from "node:path";
import test from "node:test";

const script = path.join("scripts", "release-version-check.ps1");
const overrides = path.join(
  "target",
  "updater-evidence",
  "release-gate",
  "overrides",
);

function run(...args) {
  const result = spawnSync(
    "powershell.exe",
    ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script, ...args],
    { encoding: "utf8", windowsHide: true, timeout: 120_000 },
  );
  return `${result.stdout}\n${result.stderr}`;
}

test("the release checker requires the Windows updater gate by default", { skip: process.platform !== "win32" }, () => {
  assert.match(run(), /updater gate evidence requires -UpdaterGateFrom/u);
});

test("skipping the gate needs a logged owner override", { skip: process.platform !== "win32" }, () => {
  assert.match(run("-SkipUpdaterGate"), /requires an owner override reason/u);
  const reason = `gate-test ${process.pid} ${Date.now()}`;
  const output = run("-SkipUpdaterGate", "-OwnerOverride", reason);
  assert.match(output, /OWNER OVERRIDE/u);
  const written = readdirSync(overrides).filter((name) => name.endsWith(".json"));
  try {
    const log = written.find((name) => {
      const text = readFileSync(path.join(overrides, name), "utf8");
      return text.includes(reason);
    });
    assert.ok(log, "the owner override was not logged");
  } finally {
    for (const name of written) {
      if (name.startsWith("override-")) {
        rmSync(path.join(overrides, name), { force: true });
      }
    }
  }
});
