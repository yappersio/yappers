// Build only: never starts the compiled app. Use npm run build:runtime-e2e.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { copyFile, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  runtimeBuildArgs,
  runtimeTargetDirectory,
  runtimeExecutable,
  assertRuntimeE2eExecutable,
} from "./runtime-feature.mjs";
import { hashFileSha256 } from "./binary-provenance.mjs";

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../../..");
assert.ok(!process.env.CARGO_BUILD_TARGET, "runtime test builder requires the host target");
const args = process.argv.slice(2);
assert.ok(args.length === 0 || (args.length === 1 && args[0] === "--nsis"), "usage: [--nsis]");
const nsis = args[0] === "--nsis";
assert.ok(!nsis || process.platform === "win32", "NSIS test bundle requires Windows");
const git = (...args) =>
  execFileSync("git", args, { cwd: repository, encoding: "utf8", windowsHide: true }).trim();
const sourceSha = git("rev-parse", "HEAD");
const clean = git("status", "--porcelain=v1").length === 0;
const config = {
  ...JSON.parse(await readFile(new URL("./tauri.local.json", import.meta.url), "utf8")),
  bundle: {
    createUpdaterArtifacts: false,
    windows: { certificateThumbprint: null, signCommand: null },
    macOS: { signingIdentity: null },
  },
};
const env = {
  ...process.env,
  CARGO_TARGET_DIR: runtimeTargetDirectory(repository),
  CARGO_BUILD_JOBS: "3",
  CARGO_NET_OFFLINE: "true",
  HUB_RUNTIME_E2E_BUILD: "1",
  HUB_SWARM_HOOKS_BUILD: "1",
  // runtime-e2e enables hub-store/test-support, which a release build refuses without this marker.
  HUB_UPDATER_GATE_FIXTURE: "1",
  TAURI_CONFIG: JSON.stringify(config),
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
// Keep the local mailbox host beside the runtime client; neither build starts processes.
for (const buildArgs of [
  runtimeBuildArgs(),
  ["build", "--offline", "--release", "-p", "yappers-swarm", "--bin", "yappers-swarm"],
]) {
  if (process.platform === "win32") {
    // Static arguments only; cargo.cmd is the machine-wide build-queue wrapper.
    run("cmd.exe", ["/d", "/s", "/c", `cargo ${buildArgs.join(" ")}`]);
  } else run("cargo", buildArgs);
}
const source = path.join(
  env.CARGO_TARGET_DIR,
  "release",
  process.platform === "win32" ? "hub-desktop.exe" : "hub-desktop",
);
const output = runtimeExecutable(repository, env);
await copyFile(source, output);
await assertRuntimeE2eExecutable(output);
await writeFile(
  `${output}.provenance.json`,
  JSON.stringify({
    schemaVersion: 1,
    sourceSha,
    profile: "release",
    binarySha256: await hashFileSha256(output),
    clean:
      clean &&
      git("rev-parse", "HEAD") === sourceSha &&
      git("status", "--porcelain=v1").length === 0,
  }),
);
if (nsis) {
  run(
    process.execPath,
    [
      path.join(repository, "apps/desktop/node_modules/@tauri-apps/cli/tauri.js"),
      "bundle",
      "--bundles",
      "nsis",
      "--features",
      "runtime-e2e",
      "--no-sign",
      "--ci",
      "--config",
      env.TAURI_CONFIG,
    ],
    path.join(repository, "apps/desktop"),
  );
}
console.log(`Unsigned runtime-e2e binary: ${output}`);
