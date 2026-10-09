import { afterEach, describe, expect, it, vi } from "vitest";

import {
  DEFAULT_WINDOW_COLOR,
  REVEAL_KIT_BOUND_MS,
  closeWindow,
  isWindowMaximized,
  kitsOrBound,
  minimizeWindow,
  paintWindowBackground,
  parseComputedColor,
  revealWindow,
  setChromeWindowForTest,
  setWindowFullscreen,
  subscribeWindowMaximized,
  toggleMaximizeWindow,
  type ChromeCommand,
  type ChromeWindow,
} from "./windowChromeBridge";

function fakeWindow(overrides: Partial<ChromeWindow> = {}) {
  const resized: (() => void)[] = [];
  const stop = vi.fn();
  const window: ChromeWindow = {
    minimize: vi.fn(() => Promise.resolve()),
    toggleMaximize: vi.fn(() => Promise.resolve()),
    isMaximized: vi.fn(() => Promise.resolve(false)),
    setFullscreen: vi.fn(() => Promise.resolve()),
    isFullscreen: vi.fn(() => Promise.resolve(false)),
    close: vi.fn(() => Promise.resolve()),
    onResized: vi.fn((handler: () => void) => {
      resized.push(handler);
      return Promise.resolve(stop);
    }),
    ...overrides,
  };
  return { window, resized, stop };
}

async function flush() {
  for (let i = 0; i < 5; i += 1) await Promise.resolve();
}

afterEach(() => setChromeWindowForTest(null));

describe("window chrome bridge", () => {
  it("forwards the window controls to the native window", async () => {
    const { window } = fakeWindow();
    setChromeWindowForTest(() => window);
    await minimizeWindow();
    await toggleMaximizeWindow();
    await closeWindow();
    expect(window.minimize).toHaveBeenCalledOnce();
    expect(window.toggleMaximize).toHaveBeenCalledOnce();
    expect(window.close).toHaveBeenCalledOnce();
  });

  it("reveals and paints through Yappers's own commands, in the look's colour", async () => {
    const command = vi.fn<ChromeCommand>(() => Promise.resolve());
    setChromeWindowForTest(() => null, command);
    const color = { red: 239, green: 238, blue: 234 };
    await revealWindow(color);
    await paintWindowBackground(DEFAULT_WINDOW_COLOR);
    expect(command.mock.calls).toEqual([
      ["reveal_main_window", color],
      ["set_main_window_background", DEFAULT_WINDOW_COLOR],
    ]);
    setChromeWindowForTest(() => null, () => Promise.reject(new Error("no native window")));
    await expect(revealWindow(color)).resolves.toBeUndefined();
  });

  it("waits for the experience's kits before the reveal, but never past the bound", async () => {
    vi.useFakeTimers();
    try {
      let loaded = (): void => undefined;
      const kits = new Promise<void>((resolve) => {
        loaded = resolve;
      });
      const order: string[] = [];
      const ready = kitsOrBound(kits, REVEAL_KIT_BOUND_MS).then((reason) => order.push(`reveal after ${reason}`));
      await vi.advanceTimersByTimeAsync(300);
      expect(order).toEqual([]);
      order.push("kits loaded");
      loaded();
      await ready;
      expect(order).toEqual(["kits loaded", "reveal after kits"]);

      const never = kitsOrBound(new Promise(() => undefined), REVEAL_KIT_BOUND_MS);
      let reason: string | null = null;
      void never.then((value) => {
        reason = value;
      });
      await vi.advanceTimersByTimeAsync(REVEAL_KIT_BOUND_MS - 1);
      expect(reason).toBeNull();
      await vi.advanceTimersByTimeAsync(1);
      expect(reason).toBe("bound");
      await expect(kitsOrBound(Promise.reject(new Error("kit failed")), REVEAL_KIT_BOUND_MS)).resolves.toBe("kits");
    } finally {
      vi.useRealTimers();
    }
  });

  it("reads computed colours and refuses transparent ones", () => {
    expect(parseComputedColor("rgb(16, 17, 20)")).toEqual(DEFAULT_WINDOW_COLOR);
    expect(parseComputedColor("rgba(239, 238, 234, 1)")).toEqual({ red: 239, green: 238, blue: 234 });
    expect(parseComputedColor("rgba(0, 0, 0, 0)")).toBeNull();
    expect(parseComputedColor("oklch(0.2 0.01 250)")).toBeNull();
  });

  it("swallows a missing or refusing window", async () => {
    setChromeWindowForTest(() => null);
    await expect(minimizeWindow()).resolves.toBeUndefined();
    await expect(isWindowMaximized()).resolves.toBe(false);
    const { window } = fakeWindow({
      toggleMaximize: () => Promise.reject(new Error("refused")),
      isMaximized: () => Promise.reject(new Error("refused")),
    });
    setChromeWindowForTest(() => window);
    await expect(toggleMaximizeWindow()).resolves.toBeUndefined();
    await expect(isWindowMaximized()).resolves.toBe(false);
  });

  it("makes the window full screen and says whether it is", async () => {
    let fullscreen = false;
    const { window } = fakeWindow({
      setFullscreen: vi.fn((next: boolean) => {
        fullscreen = next;
        return Promise.resolve();
      }),
      isFullscreen: () => Promise.resolve(fullscreen),
    });
    setChromeWindowForTest(() => window);
    await expect(setWindowFullscreen(true)).resolves.toBe(true);
    expect(window.setFullscreen).toHaveBeenLastCalledWith(true);
    await expect(setWindowFullscreen(false)).resolves.toBe(false);
    expect(window.setFullscreen).toHaveBeenLastCalledWith(false);
  });

  it("is never full screen without a native window or when the call is refused", async () => {
    setChromeWindowForTest(() => null);
    await expect(setWindowFullscreen(true)).resolves.toBe(false);
    const { window } = fakeWindow({ setFullscreen: () => Promise.reject(new Error("refused")) });
    setChromeWindowForTest(() => window);
    await expect(setWindowFullscreen(true)).resolves.toBe(false);
  });

  it("reports the maximise state now and after each resize, and stops cleanly", async () => {
    let maximized = false;
    const { window, resized, stop } = fakeWindow({ isMaximized: () => Promise.resolve(maximized) });
    setChromeWindowForTest(() => window);
    const listener = vi.fn();
    const unsubscribe = subscribeWindowMaximized(listener);
    await flush();
    expect(listener).toHaveBeenLastCalledWith(false);
    maximized = true;
    resized[0]?.();
    await flush();
    expect(listener).toHaveBeenLastCalledWith(true);
    unsubscribe();
    expect(stop).toHaveBeenCalledOnce();
    maximized = false;
    resized[0]?.();
    await flush();
    expect(listener).toHaveBeenCalledTimes(2);
  });
});
