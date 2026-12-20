// Makes the Windows provenance describe the executable people get. scripts/build-desktop.ps1 hashes
// the build output, but the bundler marks the copy inside the installer with its package type, so
// the installed yappers.exe has another SHA-256.
//   node scripts/release-provenance.mjs INSTALLER PROVENANCE_JSON   (rewrites the JSON)
import assert from "node:assert/strict";
import crypto from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { extractApp } from "./release-artifact-check.mjs";

const sha256 = (bytes) => crypto.createHash("sha256").update(bytes).digest("hex");

/** `built` with the installed executable's hash, once that is proven to be the marked build. */
export function installedProvenance(built, installed) {
  const marker = Buffer.from("__TAURI_BUNDLE_TYPE_VAR_NSS");
  const at = installed.indexOf(marker);
  const unmarked = Buffer.from(installed);
  if (at >= 0) unmarked.write("__TAURI_BUNDLE_TYPE_VAR_UNK", at, "latin1");
  assert.ok(at >= 0 && installed.indexOf(marker, at + 1) < 0 && sha256(unmarked) === built.binarySha256,
    "the installer's executable is not the one the provenance was made for");
  return { ...built, binarySha256: sha256(installed) };
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const [installer, file] = process.argv.slice(2);
  const published = installedProvenance(JSON.parse(readFileSync(file, "utf8")), extractApp(installer));
  writeFileSync(file, `${JSON.stringify(published)}\n`);
  console.log(`ok: the installer holds yappers.exe ${published.binarySha256}`);
}
