import { describe, expect, it } from "vitest";

import { daDe } from "./turkishHarmony";

describe("Turkish da/de after a name", () => {
  it("follows the name's last vowel", () => {
    expect(daDe("Aiko Tanaka")).toBe("da");
    expect(daDe("Deniz")).toBe("de");
    expect(daDe("Kenji Sato")).toBe("da");
    expect(daDe("Ülkü")).toBe("de");
    expect(daDe("IŞIK")).toBe("da");
    expect(daDe("XYZ")).toBe("de");
  });
});
