import { afterEach, describe, expect, it, vi } from "vitest";

import { relayLabelsStore, setRelayLabels } from "./labels";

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

afterEach(() => {
  vi.unstubAllGlobals();
  relayLabelsStore.setState({ value: "on" });
  vi.resetModules();
});

describe("Relay's header labels", () => {
  it("defaults to names and remembers the chosen value", () => {
    const local = storage();
    vi.stubGlobal("window", { localStorage: local });
    expect(relayLabelsStore.getState().value).toBe("on");
    setRelayLabels("off");
    expect(relayLabelsStore.getState().value).toBe("off");
    expect(local.getItem("hub.relay-labels.v1")).toBe("off");
  });

  it("treats an unknown stored value as names", async () => {
    vi.stubGlobal("window", { localStorage: storage({ "hub.relay-labels.v1": "icons" }) });
    vi.resetModules();
    const { relayLabelsStore: reopened } = await import("./labels");
    expect(reopened.getState().value).toBe("on");
  });
});
