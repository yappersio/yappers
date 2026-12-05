#!/usr/bin/env node
// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Sign the exact bytes of catalog.json with the owner's Ed25519 private key and
// write catalog.sig as 128 lowercase hex characters plus a newline.
//
// A Yapp update document (`<name>.update.json`, docs/design/yapps-add-link.md)
// is signed with `--update`: the signature covers "yappers-yapp-update-v1", one
// NUL byte, then the exact document bytes, and goes to `<name>.update.sig`.

import { createPrivateKey, sign } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";

function parseArgs(argv) {
  const args = { key: null, catalog: null, out: null, update: false };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    const [flag, inline] = arg.includes("=") ? arg.split("=", 2) : [arg, null];
    const value = () => {
      if (inline !== null) return inline;
      index += 1;
      return argv[index] ?? null;
    };
    if (flag === "--key") {
      args.key = value();
    } else if (flag === "--catalog") {
      args.catalog = value();
    } else if (flag === "--out") {
      args.out = value();
    } else if (flag === "--update") {
      args.update = true;
    } else if (flag === "--help" || flag === "-h") {
      args.help = true;
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }
  return args;
}

const args = parseArgs(process.argv.slice(2));
if (args.help) {
  process.stderr.write(
    "usage: node tools/webxdc-catalog/sign.mjs --key <private-key.pem> --catalog <catalog.json | name.update.json> [--update] [--out <file.sig>]\n",
  );
  process.exit(0);
}
if (!args.key || !args.catalog) {
  process.stderr.write("error: --key and --catalog are required\n");
  process.exit(1);
}

const catalogPath = resolve(args.catalog);
const defaultName = basename(catalogPath).replace(/\.json$/, "");
const out = resolve(args.out ?? join(dirname(catalogPath), `${defaultName}.sig`));
const privateKey = createPrivateKey(readFileSync(resolve(args.key)));
const UPDATE_DOMAIN = "yappers-yapp-update-v1";
const catalogBytes = readFileSync(catalogPath);
const message = args.update
  ? Buffer.concat([Buffer.from(UPDATE_DOMAIN, "utf8"), Buffer.from([0]), catalogBytes])
  : catalogBytes;
const signature = sign(null, message, privateKey);
writeFileSync(out, `${signature.toString("hex")}\n`);
