import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  MOCKUP_EXPERIENCE_KEYS,
  MOCKUP_EXPERIENCES,
  previewIds,
  type PreviewScenarioName,
} from "../../e2e/preview/index.mjs";
import { parsePlaceRef, spaceArtStore } from "../state/appearance/spaceArtStore";
import { seedMockupLocalState } from "./previewMockupSeed";

/** A `localStorage` stand-in; the tests run in Node, with no `window`. */
function memoryStorage(): Storage {
  const items = new Map<string, string>();
  return {
    get length() {
      return items.size;
    },
    clear: () => items.clear(),
    getItem: (key) => items.get(key) ?? null,
    key: (index) => [...items.keys()][index] ?? null,
    removeItem: (key) => void items.delete(key),
    setItem: (key, value) => void items.set(key, value),
  };
}

let storage: Storage;

beforeEach(() => {
  const store = spaceArtStore.getState();
  for (const key of Object.keys(store.entries)) store.set(key, null);
  storage = memoryStorage();
  vi.stubGlobal("window", { localStorage: storage });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("seedMockupLocalState", () => {
  it("seeds only current valid places under the Space ids the switcher and tiles read", () => {
    for (const expKey of MOCKUP_EXPERIENCE_KEYS) {
      const experience = MOCKUP_EXPERIENCES[expKey];
      if (experience === undefined) throw new Error(`no experience for ${expKey}`);
      seedMockupLocalState(`mockup-${expKey}` as PreviewScenarioName);
      const entries = spaceArtStore.getState().entries;
      for (const [spaceKey, place] of Object.entries(experience.places)) {
        expect(entries[previewIds.space(spaceKey)]).toEqual(parsePlaceRef(place) ?? undefined);
        expect(entries[spaceKey]).toBeUndefined();
      }
    }
  });

  it("orders the seeded Dock by the concept's switcher, under the same Space ids", () => {
    const experience = MOCKUP_EXPERIENCES.relay;
    if (experience === undefined) throw new Error("no relay experience");
    seedMockupLocalState("mockup-relay");
    const stored = storage.getItem(`hub.ui-layout.v1.${previewIds.localAccountId}`);
    const layout = JSON.parse(stored ?? "null") as {
      dock: { order: { kind: string; spaceId?: string }[] };
    };
    expect(
      layout.dock.order.filter((item) => item.kind === "space").map((item) => item.spaceId),
    ).toEqual(experience.switcherOrder.map((spaceKey) => previewIds.space(spaceKey)));
  });

  it("leaves a world that is not a mockup untouched", () => {
    seedMockupLocalState("default");
    expect(spaceArtStore.getState().entries).toEqual({});
    expect(storage.length).toBe(0);
  });

  it("seeds night's own push-to-talk key V, and no other experience's", () => {
    seedMockupLocalState("mockup-night");
    const stored = storage.getItem("hub.voice.pushToTalkShortcut.v1");
    expect(JSON.parse(stored ?? "null")).toEqual({
      binding: { code: "KeyV", ctrl: false, alt: false, shift: false, meta: false },
      global: false,
    });
  });

  it("leaves the push-to-talk key unset for a mockup with no bound key", () => {
    seedMockupLocalState("mockup-sky");
    expect(storage.getItem("hub.voice.pushToTalkShortcut.v1")).toBeNull();
  });
});
