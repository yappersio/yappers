import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

describe("link preview picture hiding (MEDIA-M2)", () => {
  it("never hides a sender file because of its name and type alone", () => {
    for (const path of [
      "./LinkPreviewCard.tsx",
      "../messages/MessageTimeline.tsx",
      "../scopedSpaces/ScopedMessageRow.tsx",
    ]) {
      expect(readFileSync(new URL(path, import.meta.url), "utf8")).not.toContain("isOrphanPreviewThumbnail");
    }
  });
});
