import { describe, expect, it } from "vitest";

import { userTextLocale } from "./userTextLang";

describe("userTextLocale", () => {
  it("case-maps names outside the DOM in their own language, else English, never the UI's", () => {
    expect(userTextLocale("Şişli")).toBe("tr");
    expect(userTextLocale("İstanbul")).toBe("tr");
    expect(userTextLocale("Gece Ekibi")).toBe("en");
    expect(userTextLocale("Çay üzüm")).toBe("en");
    expect(userTextLocale("")).toBe("en");
  });
});
