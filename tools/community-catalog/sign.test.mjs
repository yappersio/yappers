// MIT License. Copyright (c) 2026 Yappers contributors.
//
// node --test tools/community-catalog/sign.test.mjs
// Uses a throwaway key made in a temporary folder for the test alone.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { generateKeyPairSync, verify } from "node:crypto";
import { copyFileSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import { signedMessage, wholeListProblem } from "./sign.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const signer = join(here, "sign.mjs");
const initial = join(here, "..", "..", "deploy", "relay-catalog", "catalog.json");

function setup() {
  const directory = mkdtempSync(join(tmpdir(), "community-catalog-"));
  const { privateKey, publicKey } = generateKeyPairSync("ed25519");
  const keyPath = join(directory, "test-key.pem");
  writeFileSync(keyPath, privateKey.export({ type: "pkcs8", format: "pem" }));
  const catalog = join(directory, "catalog.json");
  copyFileSync(initial, catalog);
  return { directory, keyPath, catalog, publicKey };
}

function run(args) {
  return spawnSync(process.execPath, [signer, ...args], { encoding: "utf8" });
}

test("stamps, signs under the community domain, and the signature verifies", () => {
  const { directory, keyPath, catalog, publicKey } = setup();
  const result = run(["--key", keyPath, "--catalog", catalog, "--stamp-days", "180"]);
  assert.equal(result.status, 0, result.stderr);
  const bytes = readFileSync(catalog);
  const value = JSON.parse(bytes.toString("utf8"));
  assert.equal(value.expires_at - value.generated_at, 180 * 86400);
  const signature = readFileSync(join(directory, "catalog.sig"), "utf8");
  assert.match(signature, /^[0-9a-f]{128}\n$/u);
  const raw = Buffer.from(signature.trim(), "hex");
  assert.ok(verify(null, signedMessage(bytes), publicKey, raw));
  assert.ok(!verify(null, bytes, publicKey, raw), "a raw (Yapps-style) check never passes");
  assert.match(result.stdout, /public key [0-9a-f]{64}/u);
  assert.doesNotMatch(result.stdout + result.stderr, /PRIVATE KEY/u);
});

test("refuses a list the app would ignore as a whole", () => {
  const now = 1_800_000_000;
  const list = (extra) => Buffer.from(JSON.stringify({ version: 1, generated_at: now - 10, expires_at: now + 10, ...extra }));
  assert.equal(wholeListProblem(list({}), now), null);
  assert.match(wholeListProblem(list({ version: 2 }), now), /version/u);
  assert.match(wholeListProblem(list({ expires_at: now }), now), /expired/u);
  assert.match(wholeListProblem(list({ expires_at: now - 10 + 401 * 86400 }), now), /400 days/u);
  assert.match(wholeListProblem(list({ relays: Array(65).fill({}) }), now), /more than 64/u);
  assert.match(wholeListProblem(Buffer.alloc(128 * 1024 + 1, 32), now), /over/u);

  const { keyPath, catalog } = setup();
  const value = JSON.parse(readFileSync(catalog, "utf8"));
  value.expires_at = value.generated_at - 1;
  writeFileSync(catalog, JSON.stringify(value));
  const result = run(["--key", keyPath, "--catalog", catalog]);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /would ignore/u);
});
