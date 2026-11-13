// One JSON record per regression check, written under the ignored target directory.
// The runner sets REGRESSION_SUMMARY to the file for this area; a direct run uses a
// timestamped file. Records are appended as they happen so a crash keeps the evidence.
import { mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const desktop = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");

export function createCheckLog(area) {
  const file =
    process.env.REGRESSION_SUMMARY ??
    path.join(
      desktop,
      "target",
      "regression-runtime",
      `${area}-${new Date().toISOString().replace(/[:.]/gu, "-")}.json`,
    );
  const checks = [];
  let persisted = Promise.resolve();
  const flush = () => {
    persisted = writeFile(file, `${JSON.stringify({ area, checks }, null, 2)}\n`, "utf8");
    return persisted;
  };
  return {
    area,
    file,
    checks,
    async record(check) {
      checks.push(check);
      await flush();
      console.log(
        `${check.observed.toUpperCase()} ${check.issue} ${check.step}${check.detail ? `: ${check.detail}` : ""}`,
      );
      return check;
    },
    async pass(issue, step, detail = "") {
      return this.record({ issue, step, observed: "pass", detail });
    },
    async fail(issue, step, detail) {
      return this.record({ issue, step, observed: "fail", detail });
    },
    async expectedPending(issue, step, lane, detail = "") {
      return this.record({
        issue,
        step,
        observed: "expected-pending",
        detail: `lane ${lane}${detail ? `: ${detail}` : ""}`,
      });
    },
    async flush() {
      await mkdir(path.dirname(file), { recursive: true });
      return flush();
    },
    async finish() {
      await this.flush();
      return { file, checks };
    },
  };
}

export async function readSummary(file) {
  try {
    return JSON.parse(await readFile(file, "utf8"));
  } catch {
    return null;
  }
}
