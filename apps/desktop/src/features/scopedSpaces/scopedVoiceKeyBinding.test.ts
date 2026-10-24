import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";

import {
  DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE,
  loadScopedVoiceKeyLayout,
  readScopedVoiceShortcutPreference,
  scopedVoiceAccelerator,
  scopedVoiceBindingFromEvent,
  scopedVoiceBindingLabel,
  scopedVoiceBindingMatches,
  writeScopedVoiceShortcutPreference,
  type ScopedVoiceKeyBinding,
} from "./scopedVoiceKeyBinding";

const NO_MODIFIERS = { ctrlKey: false, altKey: false, shiftKey: false, metaKey: false };
const CTRL_V: ScopedVoiceKeyBinding = {
  code: "KeyV",
  ctrl: true,
  alt: false,
  shift: false,
  meta: false,
};

function memoryStorage(initial: Record<string, string> = {}): Storage {
  const values = new Map(Object.entries(initial));
  return {
    get length() {
      return values.size;
    },
    clear: () => values.clear(),
    getItem: (key: string) => values.get(key) ?? null,
    key: (index: number) => [...values.keys()][index] ?? null,
    removeItem: (key: string) => {
      values.delete(key);
    },
    setItem: (key: string, value: string) => {
      values.set(key, value);
    },
  };
}

describe("scopedVoiceBindingFromEvent", () => {
  it("takes the key's code with the modifiers held", () => {
    expect(scopedVoiceBindingFromEvent({ ...NO_MODIFIERS, code: "KeyV", ctrlKey: true })).toEqual(
      CTRL_V,
    );
  });

  it("waits for a real key while only a modifier is down", () => {
    expect(scopedVoiceBindingFromEvent({ ...NO_MODIFIERS, code: "ControlLeft", ctrlKey: true }))
      .toBeNull();
    expect(scopedVoiceBindingFromEvent({ ...NO_MODIFIERS, code: "" })).toBeNull();
  });
});

describe("scopedVoiceBindingMatches", () => {
  it("matches its key with exactly its modifiers", () => {
    expect(scopedVoiceBindingMatches(CTRL_V, { ...NO_MODIFIERS, code: "KeyV", ctrlKey: true }))
      .toBe(true);
    expect(scopedVoiceBindingMatches(CTRL_V, { ...NO_MODIFIERS, code: "KeyV" })).toBe(false);
    expect(
      scopedVoiceBindingMatches(CTRL_V, {
        ...NO_MODIFIERS,
        code: "KeyV",
        ctrlKey: true,
        shiftKey: true,
      }),
    ).toBe(false);
    expect(scopedVoiceBindingMatches(CTRL_V, { ...NO_MODIFIERS, code: "KeyB", ctrlKey: true }))
      .toBe(false);
  });
});

describe("scopedVoiceAccelerator", () => {
  it("joins the modifiers and the key code the way the global-shortcut plugin parses them", () => {
    expect(scopedVoiceAccelerator(CTRL_V)).toBe("Control+KeyV");
    expect(
      scopedVoiceAccelerator({ code: "F8", ctrl: true, alt: true, shift: true, meta: true }),
    ).toBe("Control+Alt+Shift+Super+F8");
    expect(scopedVoiceAccelerator(DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE.binding)).toBe(
      "Backquote",
    );
  });
});

describe("scopedVoiceBindingLabel", () => {
  it("names the modifiers and the key in the user's language", () => {
    expect(scopedVoiceBindingLabel(CTRL_V, enCatalog.voice)).toBe("Ctrl + V");
    const space = { ...CTRL_V, code: "Space", ctrl: false, shift: true };
    expect(scopedVoiceBindingLabel(space, enCatalog.voice)).toBe("Shift + Space");
    expect(scopedVoiceBindingLabel(space, trCatalog.voice)).toBe("Shift + Boşluk");
    expect(
      scopedVoiceBindingLabel(DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE.binding, enCatalog.voice),
    ).toBe("`");
  });

  it("names a key by what this keyboard's layout prints for it", async () => {
    const turkishQ = new Map([["Backquote", '"'], ["Comma", "ö"], ["Space", " "]]);
    Object.defineProperty(navigator, "keyboard", {
      configurable: true,
      value: { getLayoutMap: () => Promise.resolve(turkishQ) },
    });
    try {
      await loadScopedVoiceKeyLayout();
      const binding = DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE.binding;
      expect(scopedVoiceBindingLabel(binding, trCatalog.voice)).toBe('"');
      expect(scopedVoiceBindingLabel({ ...binding, code: "Comma" }, enCatalog.voice)).toBe("Ö");
      expect(scopedVoiceBindingLabel({ ...binding, code: "Space" }, trCatalog.voice)).toBe("Boşluk");
    } finally {
      Reflect.deleteProperty(navigator, "keyboard");
      await loadScopedVoiceKeyLayout();
    }
    expect(scopedVoiceBindingLabel({ ...CTRL_V, ctrl: false, code: "Comma" }, enCatalog.voice))
      .toBe(",");
  });
});

describe("the persisted shortcut preference", () => {
  it("reads back what was written", () => {
    const storage = memoryStorage();
    writeScopedVoiceShortcutPreference({ binding: CTRL_V, global: true }, () => storage);
    expect(readScopedVoiceShortcutPreference(() => storage)).toEqual({
      binding: CTRL_V,
      global: true,
    });
  });

  it("reads the defaults when nothing valid is stored or storage throws", () => {
    expect(readScopedVoiceShortcutPreference(() => memoryStorage())).toEqual(
      DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE,
    );
    for (const stored of [
      "not json",
      JSON.stringify({ binding: { ...CTRL_V, code: "ShiftLeft" }, global: false }),
      JSON.stringify({ binding: { ...CTRL_V, code: "<script>" }, global: false }),
      JSON.stringify({ binding: CTRL_V, global: "yes" }),
    ]) {
      const storage = memoryStorage({ "hub.voice.pushToTalkShortcut.v1": stored });
      expect(readScopedVoiceShortcutPreference(() => storage)).toEqual(
        DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE,
      );
    }
    const throwing = () => {
      throw new Error("storage unavailable");
    };
    expect(readScopedVoiceShortcutPreference(throwing)).toEqual(
      DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE,
    );
    expect(() =>
      writeScopedVoiceShortcutPreference({ binding: CTRL_V, global: false }, throwing),
    ).not.toThrow();
  });
});
