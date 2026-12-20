// node scripts/verify-updater-signature.mjs TAURI_CONF FILE SINCE_EPOCH_SECONDS
// Exits 0 only when FILE.sig was made since then by the private half of TAURI_CONF's updater key.
// The check is the one of the release gate (release-artifact-check.mjs).
import { readFileSync } from "node:fs";
import path from "node:path";
import { verifyUpdaterSignature } from "./release-artifact-check.mjs";

const [config, file, since] = process.argv.slice(2);
verifyUpdaterSignature({
  pubkey: JSON.parse(readFileSync(config, "utf8")).plugins.updater.pubkey,
  signature: readFileSync(`${file}.sig`, "utf8"),
  data: readFileSync(file),
  name: path.basename(file),
  since: Number(since),
});
