#!/usr/bin/env node
// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Sign the community relay and mailbox list with the owner's catalog key (the same Ed25519 key
// pair the Yapps and sticker catalogs use; the app pins its public half). The signature covers
// "yappers-community-catalog-v1", one NUL byte, then the exact bytes of catalog.json, and is
// written as 128 lowercase hex characters plus a newline to catalog.sig beside it.
//
// --stamp-days N first rewrites generated_at to now and expires_at to now + N days (at most 400),
// so a fresh list can be signed without editing timestamps by hand. The script refuses a list the
// app would refuse as a whole (wrong version, bad window, too large, too many entries), prints the
// signing key's public half and its SHA-256 fingerprint to compare with the pinned ones, and never
// writes or prints the private key.

import { createPrivateKey, createPublicKey, createHash, sign, verify } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const DOMAIN = "yappers-community-catalog-v1";
export const MAX_CATALOG_BYTES = 128 * 1024;
export const MAX_ENTRIES = 64;
export const MAX_VALIDITY_DAYS = 400;

function parseArgs(argv) {
  const args = { key: null, catalog: null, out: null, stampDays: null };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    const [flag, inline] = arg.includes("=") ? arg.split("=", 2) : [arg, null];
    const value = () => {
      if (inline !== null) return inline;
      index += 1;
      return argv[index] ?? null;
    };
    if (flag === "--key") args.key = value();
    else if (flag === "--catalog") args.catalog = value();
    else if (flag === "--out") args.out = value();
    else if (flag === "--stamp-days") args.stampDays = Number(value());
    else if (flag === "--help" || flag === "-h") args.help = true;
    else throw new Error(`unknown argument: ${arg}`);
  }
  return args;
}

/** The bytes the signature covers. */
export function signedMessage(catalogBytes) {
  return Buffer.concat([Buffer.from(DOMAIN, "utf8"), Buffer.from([0]), catalogBytes]);
}

/** Why the app would refuse this list as a whole, or null. */
export function wholeListProblem(bytes, nowSecs) {
  if (bytes.length > MAX_CATALOG_BYTES) return `catalog.json is over ${MAX_CATALOG_BYTES} bytes`;
  let value;
  try {
    value = JSON.parse(bytes.toString("utf8"));
  } catch {
    return "catalog.json is not JSON";
  }
  if (value === null || typeof value !== "object" || Array.isArray(value)) return "catalog.json is not an object";
  if (value.version !== 1) return "version must be 1";
  const { generated_at: generated, expires_at: expires } = value;
  if (!Number.isSafeInteger(generated) || !Number.isSafeInteger(expires)) return "generated_at and expires_at must be Unix seconds";
  if (expires <= generated || expires - generated > MAX_VALIDITY_DAYS * 86400) return `expires_at must be after generated_at and within ${MAX_VALIDITY_DAYS} days`;
  if (nowSecs >= expires) return "the list has already expired";
  for (const section of ["relays", "mailboxes"]) {
    const list = value[section] ?? [];
    if (!Array.isArray(list)) return `${section} must be a list`;
    if (list.length > MAX_ENTRIES) return `${section} has more than ${MAX_ENTRIES} entries`;
  }
  return null;
}

/** catalog.json with fresh timestamps, pretty-printed as committed. */
export function stamped(bytes, nowSecs, days) {
  const value = JSON.parse(bytes.toString("utf8"));
  value.generated_at = nowSecs;
  value.expires_at = nowSecs + days * 86400;
  return Buffer.from(`${JSON.stringify(value, null, 2)}\n`, "utf8");
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args.help) {
    process.stderr.write(
      "usage: node tools/community-catalog/sign.mjs --key <private-key.pem> --catalog <catalog.json> [--stamp-days 180] [--out <catalog.sig>]\n",
    );
    return 0;
  }
  if (!args.key || !args.catalog) {
    process.stderr.write("error: --key and --catalog are required\n");
    return 1;
  }
  const catalogPath = resolve(args.catalog);
  const out = resolve(args.out ?? join(dirname(catalogPath), "catalog.sig"));
  const nowSecs = Math.floor(Date.now() / 1000);
  let bytes = readFileSync(catalogPath);
  if (args.stampDays !== null) {
    if (!Number.isInteger(args.stampDays) || args.stampDays < 1 || args.stampDays > MAX_VALIDITY_DAYS) {
      process.stderr.write(`error: --stamp-days must be 1..${MAX_VALIDITY_DAYS}\n`);
      return 1;
    }
    bytes = stamped(bytes, nowSecs, args.stampDays);
    writeFileSync(catalogPath, bytes);
  }
  const problem = wholeListProblem(bytes, nowSecs);
  if (problem !== null) {
    process.stderr.write(`error: ${problem}; the app would ignore this list\n`);
    return 1;
  }
  const privateKey = createPrivateKey(readFileSync(resolve(args.key)));
  const message = signedMessage(bytes);
  const signature = sign(null, message, privateKey);
  const publicKey = createPublicKey(privateKey);
  if (!verify(null, message, publicKey, signature)) {
    process.stderr.write("error: the signature does not verify\n");
    return 1;
  }
  writeFileSync(out, `${signature.toString("hex")}\n`);
  const spki = publicKey.export({ type: "spki", format: "der" });
  const raw = spki.subarray(spki.length - 32);
  process.stdout.write(`signed ${catalogPath}\n`);
  process.stdout.write(`wrote ${out}\n`);
  process.stdout.write(`public key ${raw.toString("hex")}\n`);
  process.stdout.write(`fingerprint ${createHash("sha256").update(raw).digest("hex")}\n`);
  return 0;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = main();
}
