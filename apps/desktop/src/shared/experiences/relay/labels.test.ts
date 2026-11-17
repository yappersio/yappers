import { afterEach, describe, expect, it, vi } from "vitest";

import {
  previewRelayLabels,
  relayLabelsPreview,
  relayLabelsStore,
  setRelayLabels,
} from "./labels";

function storage(initial: Record<string, string> = {}): Storage {
  const values = new Map(Object.entries(initial));
  return {
    get length() { return values.size; },
    clear: () => values.clear(),
    getItem: (key) => values.get(key) ?? null,
    key: (index) => [...values.keys()][index] ?? null,
    removeItem: (key) => { values.delete(key); },
    setItem: (key, value) => { values.set(key, value); },
  };
}

const STORAGE_KEY = "hub.relay-labels.v1";

afterEach(() => {
  vi.unstubAllGlobals();
  relayLabelsStore.setState({ value: "on", committed: "on", preview: null });
  vi.resetModules();
});

describe("Relay's header labels", () => {
  it("defaults to names and remembers the chosen value", () => {
    const local = storage();
    vi.stubGlobal("window", { localStorage: local });
    expect(relayLabelsStore.getState().value).toBe("on");
    setRelayLabels("off");
    expect(relayLabelsStore.getState().value).toBe("off");
    expect(local.getItem(STORAGE_KEY)).toBe("off");
  });

  it("treats an unknown stored value as names", async () => {
    vi.stubGlobal("window", { localStorage: storage({ [STORAGE_KEY]: "icons" }) });
    vi.resetModules();
    const { relayLabelsStore: reopened } = await import("./labels");
    expect(reopened.getState().value).toBe("on");
  });

  it("shows a preview until Cancel restores the committed value", () => {
    const local = storage({ [STORAGE_KEY]: "on" });
    vi.stubGlobal("window", { localStorage: local });
    setRelayLabels("on");

    previewRelayLabels("off");
    expect(relayLabelsStore.getState().value).toBe("off");
    expect(relayLabelsPreview.isPending()).toBe(true);
    expect(local.getItem(STORAGE_KEY)).toBe("on");

    relayLabelsPreview.rollback();
    expect(relayLabelsStore.getState().value).toBe("on");
    expect(relayLabelsPreview.isPending()).toBe(false);
    expect(local.getItem(STORAGE_KEY)).toBe("on");
  });

  it("persists a previewed value only when Keep commits it", () => {
    const local = storage({ [STORAGE_KEY]: "on" });
    vi.stubGlobal("window", { localStorage: local });
    setRelayLabels("on");

    previewRelayLabels("off");
    expect(relayLabelsStore.getState().value).toBe("off");
    expect(local.getItem(STORAGE_KEY)).toBe("on");

    relayLabelsPreview.commit();
    expect(relayLabelsStore.getState().value).toBe("off");
    expect(relayLabelsPreview.isPending()).toBe(false);
    expect(local.getItem(STORAGE_KEY)).toBe("off");
  });
});
