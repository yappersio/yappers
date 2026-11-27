import { afterEach, describe, expect, it, vi } from "vitest";

import { watchNotificationVisibility } from "./notificationVisibility";

function fakeDocument(visibilityState: DocumentVisibilityState) {
  const listeners = new Set<() => void>();
  const doc = {
    visibilityState,
    addEventListener: vi.fn((type: string, listener: () => void) => {
      if (type === "visibilitychange") listeners.add(listener);
    }),
    removeEventListener: vi.fn((type: string, listener: () => void) => {
      if (type === "visibilitychange") listeners.delete(listener);
    }),
  };
  vi.stubGlobal("document", doc);
  return { doc, listeners };
}

function emit(listeners: Set<() => void>) {
  for (const listener of [...listeners]) listener();
}

afterEach(() => vi.unstubAllGlobals());

describe("the notification engine's visibility watch", () => {
  it("feeds the away window and removes its listener when stopped", () => {
    const away = { shown: vi.fn(), hidden: vi.fn() };
    const { doc, listeners } = fakeDocument("visible");
    const stop = watchNotificationVisibility(away, () => 123);
    expect(away.hidden).not.toHaveBeenCalled();
    emit(listeners);
    expect(away.shown).toHaveBeenCalledWith(123);
    doc.visibilityState = "hidden";
    emit(listeners);
    expect(away.hidden).toHaveBeenCalledWith(123);
    stop();
    expect(listeners.size).toBe(0);
    expect(doc.removeEventListener).toHaveBeenCalledWith("visibilitychange", expect.any(Function));
  });

  it("starts away when the page is already hidden", () => {
    const away = { shown: vi.fn(), hidden: vi.fn() };
    fakeDocument("hidden");
    const stop = watchNotificationVisibility(away, () => 50);
    expect(away.hidden).toHaveBeenCalledWith(50);
    stop();
  });
});
