import { describe, expect, it } from "vitest";

import source from "./RecoveryWordsGrid.tsx?raw";

describe("RecoveryWordsGrid", () => {
  it("sends a hand copy through the hinted host path instead of the webview's own copy", () => {
    expect(source).toContain("event.preventDefault()");
    expect(source).toContain("recoveryClipboard.copy(selection)");
    expect(source).not.toContain("recoveryClipboard.watch(");
  });
});
