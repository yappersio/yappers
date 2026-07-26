import { mkdir, mkdtemp } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..", "..");
export const visualRepositoryRoot = path.resolve(desktopDir, "..", "..");
export const visualReportRoot = path.join(
  visualRepositoryRoot,
  "target",
  "desktop-visual-report",
);

const RUN_PREFIXES = {
  capture: "capture-",
  ci: "ci-current-",
  local: "run-",
  selfTest: "self-test-",
  unitTest: "unit-test-",
};

export async function createVisualRunDirectory(kind) {
  const prefix = RUN_PREFIXES[kind];
  if (prefix === undefined) {
    throw new Error(`unsupported visual run directory kind: ${String(kind)}`);
  }
  await mkdir(visualReportRoot, { recursive: true });
  return mkdtemp(path.join(visualReportRoot, prefix));
}
