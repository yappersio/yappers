import { describe, expect, it, vi } from "vitest";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  createVisualRunDirectory,
  visualReportRoot,
  visualRepositoryRoot,
} from "./artifact-run.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));

describe("visual artifact run directories", () => {
  it("ignores the retired environment override", async () => {
    vi.stubEnv("HUB_VISUAL_SELF_TEST_REPORT_DIR", path.parse(visualReportRoot).root);
    try {
      const directory = await createVisualRunDirectory("selfTest");
      expect(isStrictDescendant(visualReportRoot, directory)).toBe(true);
      expect(directory).not.toBe(path.parse(visualReportRoot).root);
    } finally {
      vi.unstubAllEnvs();
    }
  });

  it("creates unique strict descendants of the fixed repository target", async () => {
    const first = await createVisualRunDirectory("unitTest");
    const second = await createVisualRunDirectory("unitTest");
    expect(first).not.toBe(second);
    expect(isStrictDescendant(visualReportRoot, first)).toBe(true);
    expect(isStrictDescendant(visualReportRoot, second)).toBe(true);
    expect(visualReportRoot.startsWith(visualRepositoryRoot)).toBe(true);
  });

  it("contains no recursive artifact cleanup implementation", async () => {
    const sourceFiles = [
      "artifact-run.mjs",
      "ci-artifact.mjs",
      "compare.mjs",
      "run.mjs",
      "self-test.mjs",
    ];
    const sources = await Promise.all(
      sourceFiles.map((file) => readFile(path.join(here, file), "utf8")),
    );
    expect(sources.join("\n")).not.toMatch(/\b(?:rm|remove)\s*\(/u);
  });
});

function isStrictDescendant(root, candidate) {
  const relative = path.relative(root, candidate);
  return (
    relative !== "" &&
    relative !== "." &&
    relative !== ".." &&
    !relative.startsWith(`..${path.sep}`) &&
    !path.isAbsolute(relative)
  );
}
