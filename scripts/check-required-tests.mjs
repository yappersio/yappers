// Fails when a required test did not run and pass, so a filter, a cfg or a rename cannot drop it
// silently. Usage: node scripts/check-required-tests.mjs CARGO_TEST_LOG LIST
// LIST holds one piece of a test path per line; each needs one passing test and no failing one.
import { readFileSync } from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

export function missingTests(log, list) {
  const results = [...log.replace(/\u001b\[[0-9;]*m/g, "").matchAll(/^test (\S+)(?: - should panic)? \.\.\. (ok|FAILED)\b/gm)]
    .map(([, name, outcome]) => ({ name, passed: outcome === "ok" }));
  return list.split(/\r?\n/).map((line) => line.trim()).filter((line) => line && !line.startsWith("#"))
    .flatMap((required) => {
      const matching = results.filter(({ name }) => name.includes(required));
      const failed = matching.filter(({ passed }) => !passed).map(({ name }) => name);
      if (failed.length > 0) return [`${required} (failed: ${failed.join(", ")})`];
      return matching.length > 0 ? [] : [`${required} (no matching test ran)`];
    });
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const [log, list] = process.argv.slice(2).map((file) => readFileSync(file, "utf8"));
  const missing = missingTests(log, list);
  for (const entry of missing) console.log(`::error::required test: ${entry}`);
  if (missing.length > 0) process.exit(1);
  console.log("ok: every required test ran and passed");
}
