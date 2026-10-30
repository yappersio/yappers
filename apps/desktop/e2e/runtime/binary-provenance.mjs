import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { constants, copyFile, lstat, mkdir, readFile } from "node:fs/promises";
import { createReadStream } from "node:fs";
import path from "node:path";
import { promisify } from "node:util";

const PROVENANCE_KEYS = [
  "schemaVersion",
  "sourceSha",
  "profile",
  "binarySha256",
  "clean",
];
const SOURCE_SHA = /^[0-9a-f]{40}$/u;
const BINARY_SHA256 = /^[0-9a-f]{64}$/u;
const execFileAsync = promisify(execFile);

export async function readCleanGitSourceState(repoRoot, runGit = runGitCommand) {
  const headBefore = await runGit(repoRoot, ["rev-parse", "HEAD"]);
  const status = await runGit(repoRoot, [
    "status",
    "--porcelain=v1",
    "--untracked-files=all",
  ]);
  const headAfter = await runGit(repoRoot, ["rev-parse", "HEAD"]);
  return validateGitSourceState({ headBefore, headAfter, status });
}

export async function assertGitSourceStateUnchanged(
  repoRoot,
  expectedSourceSha,
  runGit = runGitCommand,
) {
  const state = await readCleanGitSourceState(repoRoot, runGit);
  assert.equal(state.sourceSha, expectedSourceSha, "git HEAD changed during Flow 0");
  return state;
}

export function validateGitSourceState({ headBefore, headAfter, status }) {
  assert.equal(typeof headBefore, "string", "git preflight HEAD must be a string");
  assert.equal(typeof headAfter, "string", "git postflight HEAD must be a string");
  assert.equal(typeof status, "string", "git status must be a string");
  const sourceSha = headBefore.trim();
  const finalSha = headAfter.trim();
  assert.match(sourceSha, SOURCE_SHA, "git preflight HEAD is invalid");
  assert.match(finalSha, SOURCE_SHA, "git postflight HEAD is invalid");
  assert.equal(sourceSha, finalSha, "git HEAD changed while source state was inspected");
  assert.equal(status.length, 0, "Flow 0 requires a fully clean worktree");
  return Object.freeze({ sourceSha, clean: true });
}

export function resolveBinaryProvenanceFile(executable, explicitFile) {
  assert.equal(typeof executable, "string", "desktop executable path must be a string");
  assert.ok(executable.length > 0, "desktop executable path must not be empty");
  if (explicitFile !== undefined) {
    assert.equal(typeof explicitFile, "string", "desktop provenance path must be a string");
    assert.ok(explicitFile.length > 0, "desktop provenance path must not be empty");
    return path.resolve(explicitFile);
  }
  return `${path.resolve(executable)}.provenance.json`;
}

export async function loadBinaryProvenance({
  executable,
  manifestFile,
  expectedSourceSha,
  expectedProfile,
}) {
  await assertRegularFile(executable, "desktop executable");
  const [manifestBytes, measuredBinarySha256] = await Promise.all([
    readFile(manifestFile),
    hashFileSha256(executable),
  ]);
  const manifest = JSON.parse(manifestBytes.toString("utf8"));
  return validateBinaryProvenance({
    manifest,
    expectedSourceSha,
    expectedProfile,
    measuredBinarySha256,
  });
}

export async function stageRuntimeBinary({
  sourceFile,
  runtimeRoot,
  expectedBinarySha256,
  copyFileImpl = copyFile,
}) {
  assert.match(expectedBinarySha256, BINARY_SHA256, "staged binary SHA-256 is invalid");
  await assertRegularFile(sourceFile, "desktop executable");
  const binaryDirectory = path.join(runtimeRoot, "bin");
  const stagedFile = path.join(binaryDirectory, "yappers.exe");
  await mkdir(binaryDirectory, { recursive: true });
  await copyFileImpl(sourceFile, stagedFile, constants.COPYFILE_EXCL);
  await assertRegularFile(sourceFile, "desktop executable");
  await assertRegularFile(stagedFile, "staged desktop executable");
  const [sourceSha256, stagedSha256] = await Promise.all([
    hashFileSha256(sourceFile),
    hashFileSha256(stagedFile),
  ]);
  assert.equal(sourceSha256, expectedBinarySha256, "desktop executable changed during staging");
  assert.equal(stagedSha256, expectedBinarySha256, "staged desktop executable hash mismatches");
  return Object.freeze({ executable: stagedFile, binarySha256: stagedSha256 });
}

export function validateBinaryProvenance({
  manifest,
  expectedSourceSha,
  expectedProfile,
  measuredBinarySha256,
}) {
  assertPlainObject(manifest, "desktop provenance manifest");
  assert.deepEqual(
    Object.keys(manifest).sort(),
    [...PROVENANCE_KEYS].sort(),
    "desktop provenance manifest keys changed",
  );
  assert.equal(manifest.schemaVersion, 1, "desktop provenance schema version changed");
  assert.match(manifest.sourceSha, SOURCE_SHA, "desktop provenance source SHA is invalid");
  assert.equal(manifest.profile, expectedProfile, "desktop provenance profile mismatches");
  assert.match(
    manifest.binarySha256,
    BINARY_SHA256,
    "desktop provenance binary SHA-256 is invalid",
  );
  assert.equal(manifest.clean, true, "desktop provenance build was not clean");
  assert.match(expectedSourceSha, SOURCE_SHA, "expected source SHA is invalid");
  assert.match(measuredBinarySha256, BINARY_SHA256, "measured binary SHA-256 is invalid");
  assert.equal(manifest.sourceSha, expectedSourceSha, "desktop binary was built from another commit");
  assert.equal(
    manifest.binarySha256,
    measuredBinarySha256,
    "desktop executable does not match its provenance manifest",
  );
  return Object.freeze({
    schemaVersion: manifest.schemaVersion,
    sourceSha: manifest.sourceSha,
    profile: manifest.profile,
    binarySha256: manifest.binarySha256,
    clean: manifest.clean,
  });
}

function assertPlainObject(value, location) {
  assert.ok(
    value !== null && typeof value === "object" && !Array.isArray(value),
    `${location} must be an object`,
  );
  assert.equal(Object.getPrototypeOf(value), Object.prototype, `${location} must be a plain object`);
}

async function assertRegularFile(file, location) {
  const metadata = await lstat(file);
  assert.equal(metadata.isSymbolicLink(), false, `${location} must not be a symbolic link`);
  assert.equal(metadata.isFile(), true, `${location} must be a regular file`);
}

export async function hashFileSha256(file) {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(file)) hash.update(chunk);
  return hash.digest("hex");
}

async function runGitCommand(repoRoot, args) {
  const { stdout } = await execFileAsync("git", ["-C", repoRoot, ...args], {
    encoding: "utf8",
    windowsHide: true,
    maxBuffer: 1_048_576,
  });
  return args[0] === "status" ? stdout : stdout.trim();
}
