// MIT License. Copyright (c) 2026 Yappers contributors.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createPublicKey, verify } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const here = dirname(fileURLToPath(import.meta.url));
const keygen = join(here, "keygen.mjs");
const signer = join(here, "sign.mjs");
const ED25519_SPKI_PREFIX = Buffer.from("302a300506032b6570032100", "hex");

function run(script, args) {
  return spawnSync(process.execPath, [script, ...args], { encoding: "utf8" });
}

function publicKeyFromHex(hex) {
  return createPublicKey({
    key: Buffer.concat([ED25519_SPKI_PREFIX, Buffer.from(hex, "hex")]),
    format: "der",
    type: "spki",
  });
}

function writeCatalog(directory) {
  const path = join(directory, "catalog.json");
  const bytes = Buffer.from(
    JSON.stringify([
      {
        id: "org.yappers.checklist",
        name: { en: "Checklist", tr: "Yapılacaklar" },
        description: { en: "A shared list.", tr: "Ortak bir liste." },
        icon: "https://raw.githubusercontent.com/yappers/yappers-apps/main/icons/checklist.png",
        version: "1.0.0",
        url: "https://github.com/yappers/yappers-apps/releases/download/apps-v1/checklist.xdc",
        sha256: "a".repeat(64),
        size: 1234,
        licence: "MIT",
        source: "https://github.com/yappers/yappers-apps",
        minApi: 1,
      },
    ]),
    "utf8",
  );
  writeFileSync(path, bytes);
  return { path, bytes };
}

test("keygen writes a private key file and prints only the public key", () => {
  const directory = mkdtempSync(join(tmpdir(), "yappers-catalog-key-"));
  const keyPath = join(directory, "nested", "catalog-key.pem");
  const result = run(keygen, ["--out", keyPath]);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /^[0-9a-f]{64}\n$/);
  assert.equal(result.stdout.includes("PRIVATE"), false);
  assert.equal(existsSync(keyPath), true);
  assert.match(readFileSync(keyPath, "utf8"), /^-----BEGIN PRIVATE KEY-----/);

  const again = run(keygen, ["--out", keyPath]);
  assert.notEqual(again.status, 0, "an existing key is never overwritten");
});

test("sign writes a detached signature over the exact catalog bytes", () => {
  const directory = mkdtempSync(join(tmpdir(), "yappers-catalog-sign-"));
  const keyPath = join(directory, "catalog-key.pem");
  const generated = run(keygen, ["--out", keyPath]);
  assert.equal(generated.status, 0, generated.stderr);
  const publicKey = publicKeyFromHex(generated.stdout.trim());

  const catalog = writeCatalog(directory);
  const signed = run(signer, ["--key", keyPath, "--catalog", catalog.path]);
  assert.equal(signed.status, 0, signed.stderr);
  assert.equal(signed.stdout, "");
  const signaturePath = join(directory, "catalog.sig");
  const hex = readFileSync(signaturePath, "utf8");
  assert.match(hex, /^[0-9a-f]{128}\n$/);
  const signature = Buffer.from(hex.trim(), "hex");
  assert.equal(verify(null, catalog.bytes, publicKey, signature), true);

  const tampered = Buffer.from(catalog.bytes);
  tampered[0] ^= 1;
  assert.equal(verify(null, tampered, publicKey, signature), false);
});

test("sign --update signs a Yapp update document under its domain, beside it", () => {
  const directory = mkdtempSync(join(tmpdir(), "yappers-update-sign-"));
  const keyPath = join(directory, "key.pem");
  const generated = run(keygen, ["--out", keyPath]);
  assert.equal(generated.status, 0, generated.stderr);
  const publicKey = publicKeyFromHex(generated.stdout.trim());
  const documentPath = join(directory, "checklist.update.json");
  const bytes = Buffer.from(JSON.stringify({ id: "checklist", version: "1.3.0" }), "utf8");
  writeFileSync(documentPath, bytes);
  const signed = run(signer, ["--key", keyPath, "--catalog", documentPath, "--update"]);
  assert.equal(signed.status, 0, signed.stderr);
  const signature = Buffer.from(readFileSync(join(directory, "checklist.update.sig"), "utf8").trim(), "hex");
  const message = Buffer.concat([Buffer.from("yappers-yapp-update-v1"), Buffer.from([0]), bytes]);
  assert.equal(verify(null, message, publicKey, signature), true);
  assert.equal(verify(null, bytes, publicKey, signature), false, "never a raw signature");
});

test("sign refuses a missing key", () => {
  const directory = mkdtempSync(join(tmpdir(), "yappers-catalog-missing-"));
  const catalog = writeCatalog(directory);
  const result = run(signer, ["--key", join(directory, "absent.pem"), "--catalog", catalog.path]);
  assert.notEqual(result.status, 0);
});
