import assert from "node:assert/strict";
import { mkdtemp, writeFile, rm } from "node:fs/promises";
import path from "node:path";
import { createManifest } from "./updater-manifest.mjs";
const root = await mkdtemp(path.resolve("target/updater-manifest-"));
try {
  const args = { directory: root, version: "0.1.1", notes: "Fixes", repository: "yappersio/yappers-releases" };
  await assert.rejects(createManifest(args), /expected one/);
  for (const name of ["Yappers_0.1.1_x64-setup.exe", "Yappers.app.tar.gz", "Yappers_0.1.1_amd64.AppImage", "Yappers_0.1.1_amd64.deb", "Yappers-0.1.1-1.x86_64.rpm"]) {
    await writeFile(path.join(root, name), "fixture");
    await writeFile(path.join(root, `${name}.sig`), "c2lnbmF0dXJl");
  }
  await assert.rejects(createManifest(args), /both/);
  args.androidUrl = "https://example.com/v0.1.1/app.apk";
  await assert.rejects(createManifest(args), /both/);
  args.androidSha256 = "AB".repeat(32);
  const result = await createManifest(args);
  assert.deepEqual(Object.keys(result.platforms), ["windows-x86_64", "darwin-aarch64", "linux-x86_64", "linux-x86_64-deb", "linux-x86_64-rpm"]);
  assert.match(result.platforms["windows-x86_64"].url, /releases\/download\/v0.1.1\/Yappers_0.1.1_x64-setup.exe$/);
  assert.deepEqual(result.android, { version: args.version, notes: args.notes, url: args.androidUrl, sha256: "ab".repeat(32) });
  await assert.rejects(createManifest({ ...args, androidUrl: "https://example.com/v0.1.0/app.apk" }), /both/);
  await writeFile(path.join(root, "Yappers.app.tar.gz.sig"), "");
  await assert.rejects(createManifest(args), /signature/);
  console.log("Updater manifest: target mapping, missing artifacts, signatures and Android integrity checks passed.");
} finally { await rm(root, { recursive: true, force: true }); }
