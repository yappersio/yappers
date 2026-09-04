import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";

const SOURCE_SHA = /^[0-9a-f]{40}$/u;
const PROFILE = /^(?:debug|release)$/u;
const FEATURE = /^[a-z][a-z0-9-]{0,63}$/u;
const SHA256 = /^[0-9a-f]{64}$/u;
const FRONTEND_DIST_HASH_DOMAIN = Buffer.from("hub.desktop-frontend-dist.v1\0", "utf8");

export function assertDesktopBuildProvenance(value) {
  assertExactObject(value, [
    "features",
    "frontendDistSha256",
    "profile",
    "sourceSha",
    "worktreeState",
  ]);
  assert.match(value.sourceSha, SOURCE_SHA, "desktop build source SHA is invalid");
  assert.match(value.profile, PROFILE, "desktop build profile is invalid");
  assert.ok(Array.isArray(value.features), "desktop build features are invalid");
  assert.ok(
    value.features.every((feature) => typeof feature === "string" && FEATURE.test(feature)),
    "desktop build feature is invalid",
  );
  assert.deepEqual(
    value.features,
    [...new Set(value.features)].sort(),
    "desktop build features are not canonical",
  );
  assert.match(
    value.frontendDistSha256,
    SHA256,
    "desktop build frontend dist SHA-256 is invalid",
  );
  assert.match(
    value.worktreeState,
    /^(?:clean|dirty)$/u,
    "desktop build worktree state is invalid",
  );
  return value;
}

export function bindDesktopBuildProvenance(executionManifest, value) {
  const embeddedBuild = assertDesktopBuildProvenance(value);
  assert.equal(
    embeddedBuild.sourceSha,
    executionManifest.sourceSha,
    "desktop executable source SHA does not match requested HEAD",
  );
  assert.equal(
    embeddedBuild.profile,
    executionManifest.profile,
    "desktop executable profile does not match requested profile",
  );
  assert.deepEqual(
    embeddedBuild.features,
    executionManifest.features,
    "desktop executable features do not match requested features",
  );
  assert.equal(
    embeddedBuild.frontendDistSha256,
    executionManifest.frontendDistSha256,
    "desktop executable frontend dist does not match the rebuilt expected dist",
  );
  assert.equal(
    executionManifest.worktreeState,
    "clean",
    "Product-DOM execution requires a clean current worktree",
  );
  assert.equal(
    embeddedBuild.worktreeState,
    "clean",
    "Product-DOM execution rejects a binary built from a dirty worktree",
  );
  return Object.freeze({
    ...executionManifest,
    embeddedBuild: Object.freeze({
      sourceSha: embeddedBuild.sourceSha,
      profile: embeddedBuild.profile,
      features: Object.freeze([...embeddedBuild.features]),
      frontendDistSha256: embeddedBuild.frontendDistSha256,
      worktreeState: embeddedBuild.worktreeState,
    }),
  });
}

export async function hashFrontendDist(root) {
  const files = await collectFrontendDistFiles(root);
  assert.ok(files.length > 0, "Product-DOM frontend dist is empty");
  const hash = createHash("sha256");
  hash.update(FRONTEND_DIST_HASH_DOMAIN);
  for (const relative of files) {
    const relativeBytes = Buffer.from(relative, "utf8");
    const bytes = await readFile(path.join(root, ...relative.split("/")));
    hash.update(u64Bytes(relativeBytes.length));
    hash.update(relativeBytes);
    hash.update(u64Bytes(bytes.length));
    hash.update(bytes);
  }
  return hash.digest("hex");
}

async function collectFrontendDistFiles(root, relative = "") {
  const directory = path.join(root, ...relative.split("/").filter(Boolean));
  const entries = await readdir(directory, { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    assert.ok(
      entry.isDirectory() || entry.isFile(),
      "Product-DOM frontend dist contains a non-file entry",
    );
    const child = relative === "" ? entry.name : `${relative}/${entry.name}`;
    if (entry.isDirectory()) files.push(...await collectFrontendDistFiles(root, child));
    else files.push(child);
  }
  return files.sort((left, right) =>
    Buffer.compare(Buffer.from(left, "utf8"), Buffer.from(right, "utf8"))
  );
}

function u64Bytes(value) {
  const bytes = Buffer.alloc(8);
  bytes.writeBigUInt64BE(BigInt(value));
  return bytes;
}

function assertExactObject(value, keys) {
  assert.ok(value !== null && typeof value === "object" && !Array.isArray(value));
  assert.deepEqual(Object.keys(value).sort(), [...keys].sort());
}
