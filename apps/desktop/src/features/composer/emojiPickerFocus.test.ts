import { describe, expect, it } from "vitest";

import { emojiPickerReturnKey } from "./emojiPickerFocus";

describe("returning from emoji variants", () => {
  it("keeps an explicit variant that remains visible", () => {
    expect(emojiPickerReturnKey([{ key: "wave-3", baseChar: "wave" }, { key: "wave-5", baseChar: "wave" }],
      "wave-3", "wave")).toBe("wave-3");
  });
  it("uses the newly displayed tone when the old preferred-tone glyph disappeared", () => {
    expect(emojiPickerReturnKey([{ key: "smile" }, { key: "wave-5", baseChar: "wave" }],
      "wave-3", "wave")).toBe("wave-5");
  });
  it("falls back safely when a category or search no longer contains the original choice", () => {
    expect(emojiPickerReturnKey([{ key: "flag" }], "wave-3", "wave")).toBe("flag");
    expect(emojiPickerReturnKey([], "wave-3", "wave")).toBeUndefined();
  });
});
