import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const runtimeDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(runtimeDir, "..", "..", "..", "..");

test("desktop build rerun closure covers local executable inputs without broad roots", async () => {
  const [buildSource, cargoSource] = await Promise.all([
    readFile(path.join(repoRoot, "apps", "desktop", "src-tauri", "build.rs"), "utf8"),
    readFile(path.join(repoRoot, "Cargo.toml"), "utf8"),
  ]);
  const rerunFunction = buildSource.match(
    /fn emit_executable_input_reruns[\s\S]*?\n\}\n\nfn /u,
  )?.[0];
  assert.ok(rerunFunction, "desktop executable rerun function is missing");
  const repoPaths = [...rerunFunction.matchAll(/repo_root\.join\("([^"]+)"\)/gu)]
    .map((match) => match[1]);
  const manifestPaths = [...rerunFunction.matchAll(/manifest_dir\.join\("([^"]+)"\)/gu)]
    .map((match) => match[1]);

  for (const required of [
    "Cargo.toml",
    "Cargo.lock",
    "crates",
    "vendor",
    "apps/hub-mailbox",
  ]) {
    assert.ok(repoPaths.includes(required), `missing repository rerun root: ${required}`);
  }
  for (const required of [
    "Cargo.toml",
    "build.rs",
    "src",
    "icons",
    "tauri.conf.json",
    "tauri.linux.conf.json",
    "tauri.macos.conf.json",
    "../src",
    "../dist",
    "../index.html",
    "../package.json",
    "../package-lock.json",
    "../tsconfig.json",
    "../vite.config.ts",
  ]) {
    assert.ok(manifestPaths.includes(required), `missing desktop rerun input: ${required}`);
  }
  const configuredPaths = [...repoPaths, ...manifestPaths];
  assert.equal(configuredPaths.some((entry) => /(?:^|\/)target(?:\/|$)/u.test(entry)), false);
  assert.equal(configuredPaths.some((entry) => /(?:^|\/)node_modules(?:\/|$)/u.test(entry)), false);
  assert.doesNotMatch(rerunFunction, /rerun-if-changed=.*repo_root\.display/u);

  const localDependencyPaths = [...cargoSource.matchAll(/\bpath\s*=\s*"([^"]+)"/gu)]
    .map((match) => match[1]);
  assert.ok(localDependencyPaths.length > 0, "workspace has no local dependency paths");
  assert.ok(
    localDependencyPaths.every((entry) => repoPaths.some((root) => entry === root || entry.startsWith(`${root}/`))),
    "a local dependency path is outside desktop build rerun coverage",
  );
});
