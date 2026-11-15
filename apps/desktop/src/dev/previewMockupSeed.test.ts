import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  MOCKUP_EXPERIENCE_KEYS,
  MOCKUP_EXPERIENCES,
  previewIds,
  type PreviewScenarioName,
} from "../../e2e/preview/index.mjs";
import { memoryStorage, useSlot } from "../test/scopedStorage";

const SLOT = "0123456789abcdef";
const PREFIX = `a.${SLOT}.`;

let storage: Storage;
let spaceArt: typeof import("../state/appearance/spaceArtStore");
let seedMockupLocalState: typeof import("./previewMockupSeed").seedMockupLocalState;

/** The open account's keys in the page's storage, without the slot prefix. */
function accountKeys(): string[] {
  const keys: string[] = [];
  for (let index = 0; index < storage.length; index += 1) {
    const key = storage.key(index);
    if (key?.startsWith(PREFIX)) keys.push(key.slice(PREFIX.length));
  }
  return keys;
}

beforeEach(async () => {
  storage = useSlot(SLOT, memoryStorage());
  vi.resetModules();
  spaceArt = await import("../state/appearance/spaceArtStore");
  ({ seedMockupLocalState } = await import("./previewMockupSeed"));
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
      const entries = spaceArt.spaceArtStore.getState().entries;
      for (const [spaceKey, place] of Object.entries(experience.places)) {
        expect(entries[previewIds.space(spaceKey)]).toEqual(spaceArt.parsePlaceRef(place) ?? undefined);
        expect(entries[spaceKey]).toBeUndefined();
      }
    }
  });

  it("orders the seeded Dock by the concept's switcher, under the same Space ids", () => {
    const experience = MOCKUP_EXPERIENCES.relay;
    if (experience === undefined) throw new Error("no relay experience");
    seedMockupLocalState("mockup-relay");
    const stored = storage.getItem(`${PREFIX}hub.ui-layout.v1.${previewIds.localAccountId}`);
    const layout = JSON.parse(stored ?? "null") as {
      dock: { order: { kind: string; spaceId?: string }[] };
    };
    expect(
      layout.dock.order.filter((item) => item.kind === "space").map((item) => item.spaceId),
    ).toEqual(experience.switcherOrder.map((spaceKey) => previewIds.space(spaceKey)));
  });

  it("leaves a world that is not a mockup untouched", () => {
    const before = accountKeys();
    seedMockupLocalState("default");
    expect(spaceArt.spaceArtStore.getState().entries).toEqual({});
    expect(accountKeys()).toEqual(before);
  });

  it("seeds night's own push-to-talk key V, and no other experience's", () => {
    seedMockupLocalState("mockup-night");
    const stored = storage.getItem(`${PREFIX}hub.voice.pushToTalkShortcut.v1`);
    expect(JSON.parse(stored ?? "null")).toEqual({
      binding: { code: "KeyV", ctrl: false, alt: false, shift: false, meta: false },
      global: false,
    });
  });

  it("leaves the push-to-talk key unset for a mockup with no bound key", () => {
    seedMockupLocalState("mockup-sky");
    expect(storage.getItem(`${PREFIX}hub.voice.pushToTalkShortcut.v1`)).toBeNull();
  });
});
