import { describe, expect, it, vi } from "vitest";

import { renderReport, scanMotion } from "../../e2e/motion-audit.mjs";

const { mkdirSync, readFileSync, writeFileSync } = await vi.importActual<{
  mkdirSync(path: string, options: { recursive: boolean }): void;
  readFileSync(path: string, encoding: "utf8"): string;
  writeFileSync(path: string, data: string, encoding: "utf8"): void;
}>("node:fs");
const { dirname, join } = await vi.importActual<{
  dirname(path: string): string;
  join(...parts: string[]): string;
}>("node:path");
const { fileURLToPath } = await vi.importActual<{
  fileURLToPath(url: URL): string;
}>("node:url");

const desktop = fileURLToPath(new URL("../../", import.meta.url));
const allowlist = JSON.parse(
  readFileSync(join(desktop, "e2e", "motion-audit.allowlist.json"), "utf8"),
) as { entries: Array<{ key: string; reason: string }> };

describe("the motion audit", () => {
  it("keeps every non-compositor animation allowlisted with a reason", () => {
    const result = scanMotion(join(desktop, "src"), allowlist);
    const report = join(desktop, "target", "ds-batch6", "5-animation-audit", "scan-report.md");
    mkdirSync(dirname(report), { recursive: true });
    writeFileSync(report, renderReport(result), "utf8");
    expect(result.newKeys, `New animated properties:\n${result.newKeys.join("\n")}`).toEqual([]);
    expect(result.unusedKeys, `Stale allowlist:\n${result.unusedKeys.join("\n")}`).toEqual([]);
    // #46: geometry, masks and blur must stay out of transitions even if
    // someone adds a new exception to the general paint audit.
    const layoutOrFilter = /\|(?:width|height|left|right|top|bottom|(?:min-|max-)?(?:inline|block)-size|(?:min-|max-)(?:width|height)|margin[^|]*|inset[^|]*|flex-basis|grid-template-[^|]+|filter|backdrop-filter|clip-path|all)\|/;
    expect(result.occurrences.filter((row) => layoutOrFilter.test(row.key))).toEqual([]);
    for (const row of result.occurrences) {
      expect(row.reason?.trim().length ?? 0, `${row.key} needs a written reason`).toBeGreaterThan(20);
    }
    // A synchronous scan of every stylesheet and component: under the full suite's load it can pass 5 s.
  }, 30_000);
});
