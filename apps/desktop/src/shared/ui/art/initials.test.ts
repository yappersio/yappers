import { describe, expect, it } from "vitest";

import { idInitials, initials } from "./initials";

describe("initials (design-system 11.3)", () => {
  it("takes the first grapheme of the first two words", () => {
    expect(initials("Ada Lovelace", "en")).toBe("AL");
    expect(initials("grace brewster hopper", "en")).toBe("GB");
    expect(initials("Plato", "en")).toBe("P");
  });

  it("uppercases per locale", () => {
    expect(initials("ilke \u0131\u015f\u0131k", "tr")).toBe("\u0130I");
    expect(initials("ilke", "en")).toBe("I");
  });

  it("keeps a whole grapheme and skips punctuation", () => {
    expect(initials("\u00c9mile Zola", "en")).toBe("\u00c9Z");
    expect(initials("e\u0301mile zola", "en")).toBe("E\u0301Z");
    expect(initials("  -- (Ada) ", "en")).toBe("A");
  });

  it("answers a repeated name from its cache, per locale", () => {
    expect(initials("ilke ay", "tr")).toBe("\u0130A");
    expect(initials("ilke ay", "en")).toBe("IA");
    expect(initials("ilke ay", "tr")).toBe("\u0130A");
  });

  it("is empty without words, and falls back to the account id", () => {
    expect(initials("  ", "en")).toBe("");
    expect(idInitials("k7f2-0a19")).toBe("K7");
  });
});
