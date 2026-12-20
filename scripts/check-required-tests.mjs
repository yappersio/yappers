// Fails when a required test did not run and pass, so a filter, a cfg, an #[ignore] or a rename
// cannot drop it silently. Usage: node scripts/check-required-tests.mjs CARGO_TEST_LOG LIST
// LIST names one test per line, by its path or the end of it; a shared prefix names no test.
import { readFileSync } from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

export function missingTests(log, list) {
  const results = [...log.replace(/\u001b\[[0-9;]*m/g, "").matchAll(/^test (\S+)(?: - should panic)? \.\.\. (ok|FAILED|ignored)\b/gm)];
  return list.split(/\r?\n/).map((line) => line.trim()).filter((line) => line && !line.startsWith("#"))
    .flatMap((required) => {
      const outcomes = results.filter(([, name]) => `::${name}`.endsWith(`::${required}`)).map(([, , outcome]) => outcome);
      if (outcomes.length === 0) return [`${required} (did not run)`];
      const bad = outcomes.find((outcome) => outcome !== "ok");
      return bad ? [`${required} (${bad})`] : [];
    });
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const [log, list] = process.argv.slice(2).map((file) => readFileSync(file, "utf8"));
  const missing = missingTests(log, list);
  for (const entry of missing) console.log(`::error::required test: ${entry}`);
  if (missing.length > 0) process.exit(1);
  console.log("ok: every required test ran and passed");
}
