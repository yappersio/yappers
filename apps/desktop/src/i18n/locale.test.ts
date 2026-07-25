import { describe, expect, it } from "vitest";

import { DEFAULT_LOCALE, resolveLocale } from "./locale";

describe("locale resolution", () => {
  it.each(["en", "en-US", "EN-us", "en_US", " En-US "])(
    "normalizes supported locale %s",
    (input) => {
      expect(resolveLocale(input)).toBe("en");
    },
  );

  it.each(["tr", "fr-FR", "", "   ", null, undefined])(
    "falls back for unsupported locale %s",
    (input) => {
      expect(resolveLocale(input)).toBe(DEFAULT_LOCALE);
    },
  );
});
