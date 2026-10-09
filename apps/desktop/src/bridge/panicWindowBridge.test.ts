import { afterEach, describe, expect, it, vi } from "vitest";

import {
  hideWindowToTray,
  setPanicWindowForTest,
  summonWindow,
  type PanicWindow,
} from "./panicWindowBridge";

function fakeWindow(overrides: Partial<PanicWindow> = {}) {
  const window: PanicWindow = {
    isVisible: vi.fn(async () => true),
    close: vi.fn(async () => undefined),
    ...overrides,
  };
  return window;
}

afterEach(() => setPanicWindowForTest(null));

describe("bringing the window back for the panic prompt", () => {
  it("asks Yappers's own command to restore, show and focus it, and says it sat hidden", async () => {
    const window = fakeWindow({ isVisible: vi.fn(async () => false) });
    const summon = vi.fn(async () => undefined);
    setPanicWindowForTest(() => window, summon);
    expect(await summonWindow()).toBe(true);
    expect(summon).toHaveBeenCalledTimes(1);
  });

  it("says a window that was showing was showing", async () => {
    const summon = vi.fn(async () => undefined);
    setPanicWindowForTest(() => fakeWindow(), summon);
    expect(await summonWindow()).toBe(false);
    expect(summon).toHaveBeenCalledTimes(1);
  });

  it("never hides a window on a guess: an unreadable state counts as showing", async () => {
    const window = fakeWindow({
      isVisible: vi.fn(async () => {
        throw new Error("no permission");
      }),
    });
    setPanicWindowForTest(() => window, async () => undefined);
    expect(await summonWindow()).toBe(false);
  });

  it("is best effort: a refused command or no native window is no error", async () => {
    setPanicWindowForTest(() => fakeWindow(), () => Promise.reject(new Error("unknown command")));
    await expect(summonWindow()).resolves.toBe(false);
    setPanicWindowForTest(() => null, () => Promise.reject(new Error("no window")));
    await expect(summonWindow()).resolves.toBe(false);
  });
});

describe("sending the window back to the tray", () => {
  it("closes the window, which the Rust close handler turns into a hide", async () => {
    const window = fakeWindow();
    setPanicWindowForTest(() => window);
    await hideWindowToTray();
    expect(window.close).toHaveBeenCalledTimes(1);
  });

  it("is best effort too", async () => {
    setPanicWindowForTest(() => null);
    await expect(hideWindowToTray()).resolves.toBeUndefined();
    setPanicWindowForTest(() =>
      fakeWindow({
        close: vi.fn(async () => {
          throw new Error("refused");
        }),
      }),
    );
    await expect(hideWindowToTray()).resolves.toBeUndefined();
  });
});
