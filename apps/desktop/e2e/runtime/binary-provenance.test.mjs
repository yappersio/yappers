import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { copyFile, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";

import {
  assertGitSourceStateUnchanged,
  loadBinaryProvenance,
  readCleanGitSourceState,
  resolveBinaryProvenanceFile,
  stageRuntimeBinary,
  validateBinaryProvenance,
  validateGitSourceState,
} from "./binary-provenance.mjs";

const sourceSha = "1".repeat(40);
const executableBytes = Buffer.from("bounded desktop executable", "utf8");
const binarySha256 = createHash("sha256").update(executableBytes).digest("hex");

function manifest(overrides = {}) {
  return {
    schemaVersion: 1,
    sourceSha,
    profile: "debug",
    binarySha256,
    clean: true,
    ...overrides,
  };
}

function validate(value) {
  return validateBinaryProvenance({
    manifest: value,
    expectedSourceSha: sourceSha,
    expectedProfile: "debug",
    measuredBinarySha256: binarySha256,
  });
}

assert.deepEqual(validate(manifest()), manifest());
assert.throws(() => validate(null), /must be an object/u);
assert.throws(() => validate([]), /must be an object/u);
assert.throws(() => validate({ ...manifest(), extra: true }), /keys changed/u);
const missing = manifest();
delete missing.clean;
assert.throws(() => validate(missing), /keys changed/u);
assert.throws(() => validate(manifest({ schemaVersion: 2 })), /schema version/u);
assert.throws(() => validate(manifest({ sourceSha: "A".repeat(40) })), /source SHA/u);
assert.throws(() => validate(manifest({ sourceSha: "1".repeat(39) })), /source SHA/u);
assert.throws(() => validate(manifest({ profile: "release" })), /profile mismatches/u);
assert.throws(() => validate(manifest({ binarySha256: "A".repeat(64) })), /binary SHA-256/u);
assert.throws(() => validate(manifest({ binarySha256: "2".repeat(63) })), /binary SHA-256/u);
assert.throws(() => validate(manifest({ clean: false })), /was not clean/u);
assert.throws(
  () =>
    validateBinaryProvenance({
      manifest: manifest(),
      expectedSourceSha: "2".repeat(40),
      expectedProfile: "debug",
      measuredBinarySha256: binarySha256,
    }),
  /another commit/u,
);
assert.throws(
  () =>
    validateBinaryProvenance({
      manifest: manifest(),
      expectedSourceSha: sourceSha,
      expectedProfile: "debug",
      measuredBinarySha256: "2".repeat(64),
    }),
  /does not match its provenance manifest/u,
);
assert.throws(() => resolveBinaryProvenanceFile("desktop.exe", ""), /must not be empty/u);
assert.equal(
  resolveBinaryProvenanceFile("desktop.exe", undefined),
  `${path.resolve("desktop.exe")}.provenance.json`,
);
assert.deepEqual(
  validateGitSourceState({ headBefore: sourceSha, headAfter: sourceSha, status: "" }),
  { sourceSha, clean: true },
);
assert.throws(
  () => validateGitSourceState({ headBefore: sourceSha, headAfter: sourceSha, status: " M file" }),
  /fully clean worktree/u,
);
assert.throws(
  () =>
    validateGitSourceState({
      headBefore: sourceSha,
      headAfter: "2".repeat(40),
      status: "",
    }),
  /HEAD changed while source state was inspected/u,
);

const gitCalls = [];
const gitResponses = [sourceSha, "", sourceSha];
assert.deepEqual(
  await readCleanGitSourceState("repo", async (repoRoot, args) => {
    gitCalls.push({ repoRoot, args });
    return gitResponses.shift();
  }),
  { sourceSha, clean: true },
);
assert.deepEqual(
  gitCalls,
  [
    { repoRoot: "repo", args: ["rev-parse", "HEAD"] },
    {
      repoRoot: "repo",
      args: ["status", "--porcelain=v1", "--untracked-files=all"],
    },
    { repoRoot: "repo", args: ["rev-parse", "HEAD"] },
  ],
);
await assert.rejects(
  assertGitSourceStateUnchanged("repo", sourceSha, async (_repoRoot, args) =>
    args[0] === "status" ? "" : "2".repeat(40),
  ),
  /git HEAD changed during Flow 0/u,
);

const directory = await mkdtemp(path.join(os.tmpdir(), "hub-binary-provenance-"));
try {
  const executable = path.join(directory, "hub-desktop.exe");
  const manifestFile = `${executable}.provenance.json`;
  await writeFile(executable, executableBytes);
  await assert.rejects(
    loadBinaryProvenance({
      executable,
      manifestFile,
      expectedSourceSha: sourceSha,
      expectedProfile: "debug",
    }),
    (error) => error?.code === "ENOENT",
  );
  await writeFile(manifestFile, `${JSON.stringify(manifest())}\n`, "utf8");
  assert.deepEqual(
    await loadBinaryProvenance({
      executable,
      manifestFile,
      expectedSourceSha: sourceSha,
      expectedProfile: "debug",
    }),
    manifest(),
  );
  const staged = await stageRuntimeBinary({
    sourceFile: executable,
    runtimeRoot: path.join(directory, "runtime-good"),
    expectedBinarySha256: binarySha256,
  });
  assert.equal(staged.binarySha256, binarySha256);
  assert.equal(staged.executable, path.join(directory, "runtime-good", "bin", "hub-desktop.exe"));
  await assert.rejects(
    stageRuntimeBinary({
      sourceFile: executable,
      runtimeRoot: path.join(directory, "runtime-swap"),
      expectedBinarySha256: binarySha256,
      copyFileImpl: async (source, destination, mode) => {
        await writeFile(source, "source swapped after validation", "utf8");
        await copyFile(source, destination, mode);
      },
    }),
    /changed during staging|hash mismatches/u,
  );
  await writeFile(executable, executableBytes);
  const occupiedRoot = path.join(directory, "runtime-occupied");
  const occupiedBinary = path.join(occupiedRoot, "bin", "hub-desktop.exe");
  await mkdir(path.dirname(occupiedBinary), { recursive: true });
  await writeFile(occupiedBinary, "occupied", "utf8");
  await assert.rejects(
    stageRuntimeBinary({
      sourceFile: executable,
      runtimeRoot: occupiedRoot,
      expectedBinarySha256: binarySha256,
    }),
    (error) => error?.code === "EEXIST",
  );
  await writeFile(executable, "stale desktop executable", "utf8");
  await assert.rejects(
    loadBinaryProvenance({
      executable,
      manifestFile,
      expectedSourceSha: sourceSha,
      expectedProfile: "debug",
    }),
    /does not match its provenance manifest/u,
  );
  await writeFile(manifestFile, "not-json", "utf8");
  await assert.rejects(
    loadBinaryProvenance({
      executable,
      manifestFile,
      expectedSourceSha: sourceSha,
      expectedProfile: "debug",
    }),
    SyntaxError,
  );
} finally {
  await rm(directory, { recursive: true, force: true });
}

process.stdout.write("Binary provenance tests passed.\n");
