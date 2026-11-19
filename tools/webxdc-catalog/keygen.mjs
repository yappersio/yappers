#!/usr/bin/env node
// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Generate the catalog signing keypair OUTSIDE the app lane. The private key is
// written only to the path the owner gives; stdout carries only the public key.

import { generateKeyPairSync } from "node:crypto";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";

function parseArgs(argv) {
  let out = null;
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--out") {
      out = argv[index + 1] ?? null;
      index += 1;
    } else if (arg.startsWith("--out=")) {
      out = arg.slice("--out=".length);
    } else if (arg === "--help" || arg === "-h") {
      return { help: true };
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }
  return { out };
}

const args = parseArgs(process.argv.slice(2));
if (args.help) {
  process.stderr.write("usage: node tools/webxdc-catalog/keygen.mjs --out <private-key.pem>\n");
  process.exit(0);
}
if (!args.out) {
  process.stderr.write("error: --out <private-key.pem> is required\n");
  process.exit(1);
}

const out = resolve(args.out);
if (existsSync(out)) {
  process.stderr.write(`error: ${out} already exists; refusing to overwrite a private key\n`);
  process.exit(1);
}

const { privateKey, publicKey } = generateKeyPairSync("ed25519");
const privatePem = privateKey.export({ type: "pkcs8", format: "pem" });
const spki = publicKey.export({ type: "spki", format: "der" });
// Ed25519 SPKI is a fixed 12-byte prefix followed by the 32 raw key bytes.
const raw = spki.subarray(spki.length - 32);

mkdirSync(dirname(out), { recursive: true });
writeFileSync(out, privatePem, { mode: 0o600, flag: "wx" });
process.stdout.write(`${raw.toString("hex")}\n`);
