import { describe, expect, it } from "vitest";

import { userTextLang } from "./userTextLang";

describe("userTextLang", () => {
  it("marks names with letters only Turkish has as Turkish", () => {
    expect(userTextLang("\u015ei\u015fli")).toBe("tr");
    expect(userTextLang("\u0130stanbul")).toBe("tr");
    expect(userTextLang("Da\u011f")).toBe("tr");
    expect(userTextLang("\u0131\u015f\u0131k")).toBe("tr");
  });

  it("keeps everything else English, including letters both languages share", () => {
    expect(userTextLang("Night Owls")).toBe("en");
    expect(userTextLang("Book Club")).toBe("en");
    expect(userTextLang("\u00c7ay \u00d6\u011fle")).toBe("tr");
    expect(userTextLang("\u00c7ay \u00fcz\u00fcm")).toBe("en");
    expect(userTextLang("")).toBe("en");
  });
});
