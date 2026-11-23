import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import { saveAccountNoticeLanguage } from "../bridge/accountNoticeBridge";
import { I18nProvider, useI18n } from "./I18nProvider";
import {
  readLocalePreference,
  type LocalePreference,
} from "./localePreference";

vi.mock("../bridge/accountNoticeBridge", () => ({
  saveAccountNoticeLanguage: vi.fn().mockResolvedValue(undefined),
}));

function fakeStorage(initial: Record<string, string> = {}): Storage {
  const values = new Map(Object.entries(initial));
  return {
    get length() {
      return values.size;
    },
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value);
    },
    removeItem: (key: string) => {
      values.delete(key);
    },
    clear: () => values.clear(),
    key: (index: number) => Array.from(values.keys())[index] ?? null,
  };
}

type ContextValue = ReturnType<typeof useI18n>;

function Probe({ onValue }: { onValue: (value: ContextValue) => void }) {
  onValue(useI18n());
  return null;
}

function renderWith(
  initialPreference: LocalePreference,
  systemLanguages: readonly string[],
): ContextValue {
  let captured: ContextValue | null = null;
  renderToStaticMarkup(
    <I18nProvider
      initialPreference={initialPreference}
      systemLanguages={systemLanguages}
    >
      <Probe
        onValue={(value) => {
          captured = value;
        }}
      />
    </I18nProvider>,
  );
  if (captured === null) throw new Error("Probe never received a context value");
  return captured;
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.mocked(saveAccountNoticeLanguage).mockClear();
});

describe("catalog loading", () => {
  it("holds English from the start and loads Turkish once, on demand", async () => {
    vi.resetModules();
    const fresh = await import("./catalogs/loadCatalog");
    expect(fresh.loadedCatalog("en")?.settings.languageNames.en).toBe("English");
    expect(fresh.loadedCatalog("tr")).toBeNull();
    const first = fresh.loadCatalog("tr");
    expect(fresh.loadCatalog("tr")).toBe(first);
    expect((await first).settings.languageNames.tr).toBe("Türkçe");
    expect(fresh.loadedCatalog("tr")).toBe(await first);
  });

  it("loads every non-English catalog as its own chunk, once", async () => {
    vi.resetModules();
    const fresh = await import("./catalogs/loadCatalog");
    for (const locale of ["de", "es", "fr", "pt-BR"] as const) {
      expect(fresh.loadedCatalog(locale)).toBeNull();
      const first = fresh.loadCatalog(locale);
      expect(fresh.loadCatalog(locale)).toBe(first);
      expect((await first).settings.languageNames.en).toBeDefined();
      expect(fresh.loadedCatalog(locale)).toBe(await first);
    }
  });
});

describe("I18nProvider locale resolution", () => {
  it("uses an explicit English preference regardless of system languages", () => {
    const value = renderWith("en", ["tr-TR"]);
    expect(value.locale).toBe("en");
    expect(value.localeTag).toBe("en-US");
    expect(value.preference).toBe("en");
    expect(value.messages.settings.languageNames.en).toBe("English");
  });

  it("uses an explicit German preference and its regional Intl tag", () => {
    const value = renderWith("de", ["en-US"]);
    expect(value.locale).toBe("de");
    expect(value.localeTag).toBe("de-DE");
    expect(value.preference).toBe("de");
    expect(value.messages.settings.languageNames.tr).toBe("Türkisch");
  });

  it("uses an explicit Brazilian Portuguese preference and its regional Intl tag", () => {
    const value = renderWith("pt-BR", ["en-US"]);
    expect(value.locale).toBe("pt-BR");
    expect(value.localeTag).toBe("pt-BR");
    expect(value.preference).toBe("pt-BR");
  });

  it("uses an explicit Turkish preference regardless of system languages", () => {
    const value = renderWith("tr", ["en-US"]);
    expect(value.locale).toBe("tr");
    expect(value.localeTag).toBe("tr-TR");
    expect(value.preference).toBe("tr");
    expect(value.messages.settings.languageNames.tr).toBe("Türkçe");
  });

  it("defers to the OS language list for system", () => {
    const value = renderWith("system", ["ja-JP", "tr-TR"]);
    expect(value.preference).toBe("system");
    expect(value.locale).toBe("tr");
    expect(value.systemLocale).toBe("tr");
  });

  it("falls back to English when no system language is supported", () => {
    const value = renderWith("system", ["ja-JP"]);
    expect(value.locale).toBe("en");
    expect(value.systemLocale).toBe("en");
  });

  it("exposes systemLocale even when an explicit locale is chosen", () => {
    // The "System default" picker option must be able to show what
    // system resolves to even while a pinned choice is active.
    const value = renderWith("tr", ["ja-JP"]);
    expect(value.locale).toBe("tr");
    expect(value.systemLocale).toBe("en");
  });
});

describe("I18nProvider setPreference", () => {
  it("persists the chosen locale so a later mount resolves to it", () => {
    const storage = fakeStorage();
    vi.stubGlobal("localStorage", storage);

    const value = renderWith("en", ["en-US"]);
    expect(value.messages.settings.languageNames.en).toBe("English");

    // `renderToStaticMarkup` produces one static, one-shot render with no
    // live fiber tree to re-render afterwards (the same constraint the
    // comment atop `../features/scopedSpaces/ScopedSpacesRoute.test.tsx`
    // documents for a store subscription) -- so calling the captured
    // `setPreference` here cannot show *this* tree switching languages.
    // `setPreference` calls `writeLocalePreference` synchronously before
    // it ever touches React state, so the call below still lets us
    // observe persistence; the following state-update step targets a
    // render pass that already finished, which the try/catch tolerates
    // rather than failing this test over a renderer implementation
    // detail unrelated to what's being verified.
    try {
      value.setPreference("tr");
    } catch {
      // See the comment above.
    }
    expect(storage.getItem("hub.locale.v1")).toBe("tr");
    expect(readLocalePreference(() => storage)).toBe("tr");

    // What `setPreference("tr")` applied to this provider is exactly what
    // a fresh mount now reads back and renders with.
    const next = renderWith(readLocalePreference(() => storage), ["en-US"]);
    expect(next.locale).toBe("tr");
    expect(next.preference).toBe("tr");
    expect(next.messages.settings.languageNames.tr).toBe("Türkçe");
  });

  it("removes the stored key when switching back to system", () => {
    const storage = fakeStorage({ "hub.locale.v1": "tr" });
    vi.stubGlobal("localStorage", storage);

    const value = renderWith("tr", ["en-US"]);
    try {
      value.setPreference("system");
    } catch {
      // See the comment in the previous test.
    }
    expect(storage.getItem("hub.locale.v1")).toBeNull();
    expect(readLocalePreference(() => storage)).toBe("system");
  });

  it("saves the active account's notice language, and system as no language", () => {
    vi.stubGlobal("localStorage", fakeStorage());
    const value = renderWith("en", ["en-US"]);
    try {
      value.setPreference("tr");
      value.setPreference("system");
    } catch {
      // See the comment in the first setPreference test.
    }
    expect(vi.mocked(saveAccountNoticeLanguage).mock.calls).toEqual([["tr"], [null]]);
  });
});
