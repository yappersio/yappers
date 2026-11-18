import { describe, expect, it } from "vitest";

import { PREVIEW_SLOT as WORLD_SLOT, previewAccountKey } from "../../e2e/preview/index.mjs";
import { isSlot, PREVIEW_SLOT } from "../shared/storage/scopedStorage";

describe("the preview world's account slot", () => {
  it("is one slot in the page and in the preview world's own writes", () => {
    expect(isSlot(PREVIEW_SLOT)).toBe(true);
    expect(WORLD_SLOT).toBe(PREVIEW_SLOT);
    expect(previewAccountKey("hub.recovery.offer.v1")).toBe(`a.${PREVIEW_SLOT}.hub.recovery.offer.v1`);
  });
});
