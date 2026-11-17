// Runs every regression smoke in sequence and writes one combined summary for
// this run under the ignored target/regression-runtime/<run>/ directory.
// Each smoke writes its own area file with {issue, step, observed, detail}.
import { spawnSync } from "node:child_process";
import { access, mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const repository = path.resolve(here, "../../../..");
const desktop = path.resolve(here, "..");
const run = new Date().toISOString().replace(/[:.]/gu, "-");
const output = path.join(desktop, "target", "regression-runtime", run);
await mkdir(output, { recursive: true });
const areas = [
  ["people", "regression-people-runtime-smoke.mjs"],
  ["onboarding", "regression-onboarding-runtime-smoke.mjs"],
  ["spaces", "regression-spaces-runtime-smoke.mjs"],
  ["settings", "regression-settings-runtime-smoke.mjs"],
  ["pairing", "regression-pairing-runtime-smoke.mjs"],
  ["accounts", "regression-accounts-runtime-smoke.mjs"],
  ["chats", "regression-chats-runtime-smoke.mjs"],
  ["recover", "regression-recover-runtime-smoke.mjs"],
  ["edge", "regression-edge-runtime-smoke.mjs"],
];
const only = process.argv.find((argument) => argument.startsWith("--only="))?.slice(7);
const selected = only === undefined ? areas : areas.filter(([area]) => area === only);
if (selected.length === 0) {
  console.error(`Unknown area ${only}; choose ${areas.map(([area]) => area).join(", ")}`);
  process.exit(2);
}
const checks = [];
const failures = [];
for (const [area, file] of selected) {
  const summaryFile = path.join(output, `${area}.json`);
  console.log(`\n== ${area} ==`);
  const result = spawnSync(
    process.execPath,
    [path.join(here, file)],
    {
      cwd: repository,
      stdio: "inherit",
      env: {
        ...process.env,
        HUB_E2E_NETWORK_MODE: "local",
        HUB_E2E_BACKGROUND: "1",
        HUB_E2E_RESTART_EXITS: "1",
        HUB_E2E_USER_PRESENCE: "unavailable",
        REGRESSION_SUMMARY: summaryFile,
      },
      timeout: 30 * 60_000,
    },
  );
  let areaChecks = [];
  try {
    areaChecks = JSON.parse(await readFile(summaryFile, "utf8")).checks ?? [];
  } catch {
    areaChecks = [];
  }
  if (areaChecks.length === 0) {
    areaChecks.push({
      issue: area,
      step: "smoke process",
      observed: "fail",
      detail:
        result.error?.message ??
        `exit ${result.status ?? "signal"} without a summary (${file})`,
    });
  }
  for (const check of areaChecks) {
    checks.push(check);
    if (check.observed === "fail") failures.push(check);
  }
  let aborted = true;
  try {
    await access(`${summaryFile}.abort`);
  } catch {
    aborted = false;
  }
  if (aborted) {
    console.error(`A client took the owner's foreground during ${area}; stopping all runs.`);
    break;
  }
}
const summary = {
  run,
  startedAt: run,
  finishedAt: new Date().toISOString(),
  checks,
  counts: {
    pass: checks.filter((check) => check.observed === "pass").length,
    fail: checks.filter((check) => check.observed === "fail").length,
    expectedPending: checks.filter((check) => check.observed === "expected-pending").length,
  },
};
await writeFile(path.join(output, "summary.json"), `${JSON.stringify(summary, null, 2)}\n`, "utf8");
console.log(
  `\nRegression runtime ${failures.length === 0 ? "passed" : "FAILED"}: ` +
    `${summary.counts.pass} pass, ${summary.counts.fail} fail, ` +
    `${summary.counts.expectedPending} expected-pending; evidence: ${output}`,
);
if (failures.length > 0) process.exitCode = 1;
