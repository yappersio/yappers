import { describe, expect, it } from "vitest";

import { titleTextLang, userTextLang, userTextLocale } from "./userTextLang";

describe("userTextLang", () => {
  it("marks names with letters only Turkish has as Turkish", () => {
    expect(userTextLang("\u015ei\u015fli")).toBe("tr");
    expect(userTextLang("\u0130stanbul")).toBe("tr");
    expect(userTextLang("Da\u011f")).toBe("tr");
    expect(userTextLang("\u0131\u015f\u0131k")).toBe("tr");
    expect(userTextLang("\u00c7ay \u00d6\u011fle")).toBe("tr");
  });

  it("never forces English: everything else inherits the document's language", () => {
    expect(userTextLang("Gece Ekibi")).toBeUndefined();
    expect(userTextLang("Night Owls")).toBeUndefined();
    expect(userTextLang("\u00c7ay \u00fcz\u00fcm")).toBeUndefined();
    expect(userTextLang("")).toBeUndefined();
  });

  it("a Turkish document uppercases an inheriting name with dotted capitals", () => {
    expect("Gece Ekibi".toLocaleUpperCase("tr")).toBe("GECE EK\u0130B\u0130");
  });
});

describe("userTextLocale", () => {
  it("case-maps names outside the DOM in their own language, else English, never the UI's", () => {
    expect(userTextLocale("\u015ei\u015fli")).toBe("tr");
    expect(userTextLocale("Gece Ekibi")).toBe("en");
    expect(userTextLocale("")).toBe("en");
  });
});

describe("titleTextLang", () => {
  it("is Turkish only for a title with a Turkish letter, else English", () => {
    expect(titleTextLang("Bitcoin")).toBe("en");
    expect(titleTextLang("Gece Ekibi")).toBe("en");
    expect(titleTextLang("Gölbaşı")).toBe("tr");
    expect(titleTextLang("çay ocağı")).toBe("tr");
    expect(titleTextLang("")).toBe("en");
  });
});
