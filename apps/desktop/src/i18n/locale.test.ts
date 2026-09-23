import { describe, expect, it } from "vitest";

import { DEFAULT_LOCALE, isLocale, preferredLocale } from "./locale";

describe("locale normalization", () => {
  it.each(["en", "en-US", "EN-us", "en_US", " En-US "])(
    "normalizes supported locale %s",
    (input) => {
      expect(preferredLocale([input])).toBe("en");
    },
  );

  it.each(["tr", "tr-TR", "TR_tr"])(
    "normalizes supported locale %s",
    (input) => {
      expect(preferredLocale([input])).toBe("tr");
    },
  );

  it.each(["fr-FR", "", "   "])(
    "falls back for unsupported locale %s",
    (input) => {
      expect(preferredLocale([input])).toBe(DEFAULT_LOCALE);
    },
  );
});

describe("preferredLocale", () => {
  it("picks the first supported preference", () => {
    expect(preferredLocale(["fr-FR", "tr-TR", "en-US"])).toBe("tr");
  });

  it("skips unsupported preferences in favor of a later supported one", () => {
    expect(preferredLocale(["de-DE", "es-ES", "en-US"])).toBe("en");
  });

  it("does not let a fallback resolution count as a match", () => {
    expect(preferredLocale(["fr-FR", "tr-TR"])).toBe("tr");
    expect(preferredLocale(["fr-FR", "de-DE"])).toBe(DEFAULT_LOCALE);
  });

  it("returns the default locale for an empty preference list", () => {
    expect(preferredLocale([])).toBe(DEFAULT_LOCALE);
  });

  it("returns the default locale when preferences are undefined", () => {
    expect(preferredLocale(undefined)).toBe(DEFAULT_LOCALE);
  });
});

describe("isLocale", () => {
  it.each(["en", "tr"])("accepts the exact supported code %s", (input) => {
    expect(isLocale(input)).toBe(true);
  });

  it.each(["EN", "en-US", "tr_TR", "fr", "", " en", "system"])(
    "rejects anything that is not an exact supported code: %s",
    (input) => {
      expect(isLocale(input)).toBe(false);
    },
  );
});
