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

  it.each([
    ["de", "de"],
    ["de-DE", "de"],
    ["de-AT", "de"],
    ["es", "es"],
    ["es-MX", "es"],
    ["es-419", "es"],
    ["fr", "fr"],
    ["fr-CA", "fr"],
    ["pt", "pt-BR"],
    ["pt-BR", "pt-BR"],
    ["pt_BR", "pt-BR"],
    ["pt-br", "pt-BR"],
    ["pt-PT", "pt-BR"],
  ])("maps %s to %s", (input, expected) => {
    expect(preferredLocale([input])).toBe(expected);
  });

  it.each(["ja", "", "   "])(
    "falls back for unsupported locale %s",
    (input) => {
      expect(preferredLocale([input])).toBe(DEFAULT_LOCALE);
    },
  );
});

describe("preferredLocale", () => {
  it("picks the first supported preference", () => {
    expect(preferredLocale(["fr-FR", "tr-TR", "en-US"])).toBe("fr");
  });

  it("skips unsupported preferences in favor of a later supported one", () => {
    expect(preferredLocale(["ja", "fr"])).toBe("fr");
    expect(preferredLocale(["ja", "de-AT", "en-US"])).toBe("de");
  });

  it("does not let a fallback resolution count as a match", () => {
    expect(preferredLocale(["ja", "tr-TR"])).toBe("tr");
    expect(preferredLocale(["ja", "ko"])).toBe(DEFAULT_LOCALE);
  });

  it("returns the default locale for an empty preference list", () => {
    expect(preferredLocale([])).toBe(DEFAULT_LOCALE);
  });

  it("returns the default locale when preferences are undefined", () => {
    expect(preferredLocale(undefined)).toBe(DEFAULT_LOCALE);
  });
});

describe("isLocale", () => {
  it.each(["en", "tr", "de", "es", "fr", "pt-BR"])(
    "accepts the exact supported code %s",
    (input) => {
      expect(isLocale(input)).toBe(true);
    },
  );

  it.each(["EN", "en-US", "tr_TR", "de-AT", "pt", "pt-br", "", " en", "system"])(
    "rejects anything that is not an exact supported code: %s",
    (input) => {
      expect(isLocale(input)).toBe(false);
    },
  );
});
