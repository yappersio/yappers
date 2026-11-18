import { afterEach, describe, expect, it, vi } from "vitest";

import { useSlot } from "../../../test/scopedStorage";

const SLOT = "0123456789abcdef";

const STORAGE_KEY = "hub.relay-labels.v1";

/** Re-imports Relay's labels over the open account's storage, with an optional stored value. */
async function load(stored?: string) {
  vi.resetModules();
  const { accountStorage } = await import("../../storage/scopedStorage");
  if (stored !== undefined) accountStorage.setItem(STORAGE_KEY, stored);
  const labels = await import("./labels");
  return { accountStorage, ...labels };
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetModules();
});

describe("Relay's header labels", () => {
  it("defaults to names and remembers the chosen value", async () => {
    useSlot(SLOT);
    const { accountStorage, relayLabelsStore, setRelayLabels } = await load();
    expect(relayLabelsStore.getState().value).toBe("on");
    setRelayLabels("off");
    expect(relayLabelsStore.getState().value).toBe("off");
    expect(accountStorage.getItem(STORAGE_KEY)).toBe("off");
  });

  it("treats an unknown stored value as names", async () => {
    useSlot(SLOT);
    const { relayLabelsStore } = await load("icons");
    expect(relayLabelsStore.getState().value).toBe("on");
  });

  it("shows a preview until Cancel restores the committed value", async () => {
    useSlot(SLOT);
    const {
      accountStorage,
      previewRelayLabels,
      relayLabelsPreview,
      relayLabelsStore,
      setRelayLabels,
    } = await load("on");
    setRelayLabels("on");

    previewRelayLabels("off");
    expect(relayLabelsStore.getState().value).toBe("off");
    expect(relayLabelsPreview.isPending()).toBe(true);
    expect(accountStorage.getItem(STORAGE_KEY)).toBe("on");

    relayLabelsPreview.rollback();
    expect(relayLabelsStore.getState().value).toBe("on");
    expect(relayLabelsPreview.isPending()).toBe(false);
    expect(accountStorage.getItem(STORAGE_KEY)).toBe("on");
  });

  it("persists a previewed value only when Keep commits it", async () => {
    useSlot(SLOT);
    const {
      accountStorage,
      previewRelayLabels,
      relayLabelsPreview,
      relayLabelsStore,
      setRelayLabels,
    } = await load("on");
    setRelayLabels("on");

    previewRelayLabels("off");
    expect(relayLabelsStore.getState().value).toBe("off");
    expect(accountStorage.getItem(STORAGE_KEY)).toBe("on");

    relayLabelsPreview.commit();
    expect(relayLabelsStore.getState().value).toBe("off");
    expect(relayLabelsPreview.isPending()).toBe(false);
    expect(accountStorage.getItem(STORAGE_KEY)).toBe("off");
  });
});
