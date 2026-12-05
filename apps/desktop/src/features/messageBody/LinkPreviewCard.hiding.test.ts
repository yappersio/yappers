import { describe, expect, it } from "vitest";

import card from "./LinkPreviewCard.tsx?raw";
import timeline from "../messages/MessageTimeline.tsx?raw";
import scopedRow from "../scopedSpaces/ScopedMessageRow.tsx?raw";

describe("link preview picture hiding (MEDIA-M2)", () => {
  it("never hides a sender file because of its name and type alone", () => {
    for (const source of [card, timeline, scopedRow]) {
      expect(source).not.toContain("isOrphanPreviewThumbnail");
    }
  });
});
