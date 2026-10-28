// Build only: never starts the compiled app. Use npm run build:runtime-e2e.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFile, readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  RUNTIME_BUILD_ARGS,
  runtimeTargetDirectory,
  runtimeExecutable,
  assertRuntimeE2eExecutable,
} from "./runtime-feature.mjs";

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../../..");
const env = {
  ...process.env,
  CARGO_TARGET_DIR: runtimeTargetDirectory(repository),
  CARGO_BUILD_JOBS: "3",
  CARGO_NET_OFFLINE: "true",
  HUB_RUNTIME_E2E_BUILD: "1",
  TAURI_CONFIG: await readFile(new URL("./tauri.local.json", import.meta.url), "utf8"),
};
function run(executable, args, cwd = repository) {
  const result = spawnSync(executable, args, { cwd, env, stdio: "inherit", windowsHide: true });
  if (result.error) throw result.error;
  assert.equal(result.status, 0, "runtime-e2e build failed");
}
assert.ok(env.npm_execpath, "Use npm run build:runtime-e2e");
run(
  process.execPath,
  [env.npm_execpath, "run", "build:web"],
  path.join(repository, "apps/desktop"),
);
if (process.platform === "win32") {
  // Static command only; cargo.cmd is the machine-wide build-queue wrapper.
  run("cmd.exe", ["/d", "/s", "/c", `cargo ${RUNTIME_BUILD_ARGS.join(" ")}`]);
} else run("cargo", RUNTIME_BUILD_ARGS);
const source = path.join(
  env.CARGO_TARGET_DIR,
  "release",
  process.platform === "win32" ? "hub-desktop.exe" : "hub-desktop",
);
const output = runtimeExecutable(repository, env);
await copyFile(source, output);
await assertRuntimeE2eExecutable(output);
console.log(`Unsigned runtime-e2e binary: ${output}`);
