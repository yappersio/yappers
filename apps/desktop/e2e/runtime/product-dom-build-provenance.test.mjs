import assert from "node:assert/strict";
import { mkdtemp, mkdir, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import {
  assertDesktopBuildProvenance,
  bindDesktopBuildProvenance,
  hashFrontendDist,
} from "./product-dom-build-provenance.mjs";

const sourceSha = "a".repeat(40);
const frontendDistSha256 = "d".repeat(64);
const manifest = {
  sourceSha,
  profile: "release",
  features: ["custom-protocol"],
  frontendDistSha256,
  embeddedBuild: null,
  worktreeState: "clean",
};
const exact = {
  sourceSha,
  profile: "release",
  features: ["custom-protocol"],
  frontendDistSha256,
  worktreeState: "clean",
};

test("binds exact executable provenance", () => {
  const bound = bindDesktopBuildProvenance(manifest, exact);
  assert.deepEqual(bound.embeddedBuild, exact);
});

for (const [label, value] of [
  ["stale source", { ...exact, sourceSha: "b".repeat(40) }],
  ["profile mismatch", { ...exact, profile: "debug" }],
  ["feature mismatch", { ...exact, features: ["custom-protocol", "webdriver"] }],
  ["frontend dist mismatch", { ...exact, frontendDistSha256: "e".repeat(64) }],
  ["dirty build", { ...exact, worktreeState: "dirty" }],
]) {
  test(`rejects ${label}`, () => {
    assert.throws(() => bindDesktopBuildProvenance(manifest, value));
  });
}

for (const value of [
  null,
  { ...exact, sourceSha: "bad" },
  { ...exact, profile: "other" },
  { ...exact, features: ["webdriver", "custom-protocol"] },
  { ...exact, features: ["custom-protocol", "custom-protocol"] },
  { ...exact, frontendDistSha256: "bad" },
  { ...exact, worktreeState: "unknown" },
  { ...exact, extra: true },
]) {
  test("rejects malformed executable provenance", () => {
    assert.throws(() => assertDesktopBuildProvenance(value));
  });
}

test("hashes the complete frontend dist by canonical path and bytes", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "hub-product-dom-dist-"));
  try {
    await mkdir(path.join(root, "assets"));
    await writeFile(path.join(root, "index.html"), "index-v1", "utf8");
    await writeFile(path.join(root, "assets", "app.js"), "app-v1", "utf8");
    const first = await hashFrontendDist(root);
    assert.match(first, /^[0-9a-f]{64}$/u);
    assert.equal(await hashFrontendDist(root), first);

    await writeFile(path.join(root, "assets", "app.js"), "app-v2", "utf8");
    assert.notEqual(await hashFrontendDist(root), first);
    await writeFile(path.join(root, "assets", "app.js"), "app-v1", "utf8");
    await writeFile(path.join(root, "assets", "extra.js"), "", "utf8");
    assert.notEqual(await hashFrontendDist(root), first);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("orders Unicode frontend paths by UTF-8 bytes like the Rust build", async () => {
  const firstRoot = await mkdtemp(path.join(os.tmpdir(), "hub-product-dom-unicode-a-"));
  const secondRoot = await mkdtemp(path.join(os.tmpdir(), "hub-product-dom-unicode-b-"));
  const names = ["\u{10000}.js", "\uE000.js"];
  try {
    for (const name of names) await writeFile(path.join(firstRoot, name), name, "utf8");
    for (const name of [...names].reverse()) {
      await writeFile(path.join(secondRoot, name), name, "utf8");
    }
    assert.equal(await hashFrontendDist(firstRoot), await hashFrontendDist(secondRoot));
  } finally {
    await Promise.all([
      rm(firstRoot, { recursive: true, force: true }),
      rm(secondRoot, { recursive: true, force: true }),
    ]);
  }
});
