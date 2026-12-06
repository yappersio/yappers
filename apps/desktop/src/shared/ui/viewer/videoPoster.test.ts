import { describe, expect, it } from "vitest";

import { INLINE_ATTACHMENT_MAX_BYTES } from "./inlineAttachmentPreview";
import { videoPosterEligible } from "./videoPoster";

describe("videoPosterEligible", () => {
  it("draws a poster only for a video already here and inside the inline budget", () => {
    expect(videoPosterEligible({ sizeBytes: 1_000 }, true)).toBe(true);
    expect(videoPosterEligible({ sizeBytes: 1_000 }, false)).toBe(false);
    expect(videoPosterEligible({ sizeBytes: INLINE_ATTACHMENT_MAX_BYTES + 1 }, true)).toBe(false);
    expect(videoPosterEligible({ sizeBytes: 0 }, true)).toBe(false);
  });
});
