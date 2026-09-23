import { describe, expect, it } from "vitest";

import {
  readLocalePreference,
  resolveLocalePreference,
  writeLocalePreference,
} from "./localePreference";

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

function throwingStorage(): Storage {
  const explode = () => {
    throw new Error("storage unavailable");
  };
  return {
    get length(): number {
      return explode();
    },
    getItem: explode,
    setItem: explode,
    removeItem: explode,
    clear: explode,
    key: explode,
  };
}

describe("readLocalePreference", () => {
  it("round-trips a stored explicit locale", () => {
    const storage = fakeStorage({ "hub.locale.v1": "tr" });
    expect(readLocalePreference(() => storage)).toBe("tr");
  });

  it("reads system when no key is stored", () => {
    expect(readLocalePreference(() => fakeStorage())).toBe("system");
  });

  it("reads system for an invalid stored value", () => {
    const storage = fakeStorage({ "hub.locale.v1": "fr" });
    expect(readLocalePreference(() => storage)).toBe("system");
  });

  it("reads system for a blank stored value", () => {
    const storage = fakeStorage({ "hub.locale.v1": "" });
    expect(readLocalePreference(() => storage)).toBe("system");
  });

  it("never throws when storage throws", () => {
    expect(() => readLocalePreference(() => throwingStorage())).not.toThrow();
    expect(readLocalePreference(() => throwingStorage())).toBe("system");
  });

  it("never throws when the getter itself throws", () => {
    const getStorage = (): Storage => {
      throw new Error("no storage in this context");
    };
    expect(() => readLocalePreference(getStorage)).not.toThrow();
    expect(readLocalePreference(getStorage)).toBe("system");
  });
});

describe("writeLocalePreference", () => {
  it("round-trips an explicit locale through write then read", () => {
    const storage = fakeStorage();
    writeLocalePreference("tr", () => storage);
    expect(storage.getItem("hub.locale.v1")).toBe("tr");
    expect(readLocalePreference(() => storage)).toBe("tr");
  });

  it("removes the stored key when writing system", () => {
    const storage = fakeStorage({ "hub.locale.v1": "tr" });
    writeLocalePreference("system", () => storage);
    expect(storage.getItem("hub.locale.v1")).toBeNull();
    expect(readLocalePreference(() => storage)).toBe("system");
  });

  it("never throws when storage throws", () => {
    expect(() =>
      writeLocalePreference("tr", () => throwingStorage()),
    ).not.toThrow();
    expect(() =>
      writeLocalePreference("system", () => throwingStorage()),
    ).not.toThrow();
  });

  it("never throws when the getter itself throws", () => {
    const getStorage = (): Storage => {
      throw new Error("no storage in this context");
    };
    expect(() => writeLocalePreference("tr", getStorage)).not.toThrow();
  });
});

describe("resolveLocalePreference", () => {
  it("defers to preferredLocale for system", () => {
    expect(resolveLocalePreference("system", ["tr-TR", "en-US"])).toBe("tr");
    expect(resolveLocalePreference("system", ["fr-FR", "en-US"])).toBe("en");
    expect(resolveLocalePreference("system", undefined)).toBe("en");
  });

  it("returns the explicit choice regardless of the system languages", () => {
    expect(resolveLocalePreference("tr", ["en-US"])).toBe("tr");
    expect(resolveLocalePreference("en", ["tr-TR"])).toBe("en");
    expect(resolveLocalePreference("en", undefined)).toBe("en");
  });
});
