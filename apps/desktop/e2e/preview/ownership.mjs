// The ownership map both package scripts read (hub-rebuild-plan.md 2.2, 4):
// `check-owned.mjs` judges tsc diagnostics by it and `commit-owned.mjs`
// stages by it, so the two must agree on who owns a path.
//
// Keys: a key with no prefix is relative to `apps/desktop/src/`; a key
// starting with `apps/desktop/` is relative to the repository root. A
// package may also hold `prefixes` that claim every path under them (P0's
// `e2e/preview/`, P12's broader `e2e/`). An explicit file entry always wins
// over a prefix, and among prefixes the longest match wins.

import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));

export function loadOwnership() {
  return JSON.parse(readFileSync(path.join(here, "ownership.json"), "utf8"));
}

/** The package id owning `key`, or `null` if it is FROZEN or unlisted. */
export function ownerOf(ownership, key) {
  for (const [id, files] of Object.entries(ownership.packages)) {
    if (files.includes(key)) return id;
  }
  let bestPrefixOwner = null;
  let bestPrefixLength = -1;
  for (const [id, prefixes] of Object.entries(ownership.prefixes ?? {})) {
    for (const prefix of prefixes) {
      if (key.startsWith(prefix) && prefix.length > bestPrefixLength) {
        bestPrefixOwner = id;
        bestPrefixLength = prefix.length;
      }
    }
  }
  return bestPrefixOwner;
}
