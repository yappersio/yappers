import { describe, expect, it } from "vitest";

import { fnv1a32 } from "./seed";
import { baseSpaceCode, spaceCode, spaceCodes } from "./spaceCode";

describe("Space codes (design-system 11.3)", () => {
  it("derives the documented examples", () => {
    expect(baseSpaceCode("Tokyo")).toBe("TKY");
    expect(baseSpaceCode("Istanbul")).toBe("IST");
    expect(baseSpaceCode("Night Shift")).toBe("NSH");
    expect(baseSpaceCode("Field Lab")).toBe("FLB");
    expect(baseSpaceCode("Aile")).toBe("ALE");
  });

  it("uses letters only and ignores punctuation, digits and emoji", () => {
    expect(baseSpaceCode("  night-shift 2026 \u{1F319}")).toBe("NSH");
    expect(baseSpaceCode("42")).toBe("");
  });

  it("uppercases in the name's own language, not the UI locale", () => {
    expect(baseSpaceCode("izmir \u015fubesi")).toBe("\u0130\u015eB");
    expect(spaceCode("izmir \u015fubesi", "tr", new Set())).toBe("\u0130\u015eB");
    expect(baseSpaceCode("iris")).toBe("IRS");
  });

  it("never grows past three characters when a capital expands", () => {
    expect(baseSpaceCode("A\u00dfmann", "de")).toBe("ASM");
    expect(baseSpaceCode("\ufb01eld lab", "en")).toHaveLength(3);
    expect(spaceCode("A\u00dfmann", "de", new Set(["ASM"]))).toBe("AS2");
  });

  it("pads a short code with the next letters", () => {
    expect(baseSpaceCode("Ai")).toBe("AI");
    expect(baseSpaceCode("Oya")).toBe("OYA");
  });

  it("replaces the last letter with a digit 2 to 9 when the code is taken", () => {
    expect(spaceCode("Tokyo", "en", new Set(["TKY"]))).toBe("TK2");
    expect(spaceCode("Tokyo", "en", new Set(["TKY", "TK2"]))).toBe("TK3");
  });

  it("resolves collisions in fnv1a32(spaceId) order, never in list order", () => {
    const spaces = [
      { id: "b-space", name: "Tokyo" },
      { id: "a-space", name: "Tokyo Kyoto" },
      { id: "c-space", name: "Tokyo" },
    ];
    const codes = spaceCodes(spaces);
    expect(spaceCodes([...spaces].reverse())).toEqual(codes);
    const [first] = spaces
      .filter((space) => space.name === "Tokyo")
      .sort((a, b) => fnv1a32(a.id) - fnv1a32(b.id));
    expect(codes.get(first.id)).toBe("TKY");
    expect(new Set(codes.values()).size).toBe(3);
  });
});
