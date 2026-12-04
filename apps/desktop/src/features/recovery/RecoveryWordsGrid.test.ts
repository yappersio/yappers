import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

describe("RecoveryWordsGrid", () => {
  it("sends a hand copy through the hinted host path instead of the webview's own copy", () => {
    const source = readFileSync(new URL("./RecoveryWordsGrid.tsx", import.meta.url), "utf8");
    expect(source).toContain("event.preventDefault()");
    expect(source).toContain("recoveryClipboard.copy(selection)");
    expect(source).not.toContain("recoveryClipboard.watch(");
  });
});
