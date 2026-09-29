import type { Image } from "@tauri-apps/api/image";
import { describe, expect, it, vi } from "vitest";

import {
  BADGE_DEBOUNCE_MS,
  badgeLabel,
  createTaskbarBadge,
  usesOverlayIcon,
  type BadgeTarget,
  type TaskbarBadgeDeps,
} from "./taskbarBadge";

const ICON = { rid: 7 } as unknown as Image;

async function flush() {
  for (let index = 0; index < 10; index += 1) await Promise.resolve();
}

function setup(overrides: Partial<TaskbarBadgeDeps> = {}, target: BadgeTarget | null = null) {
  const window: BadgeTarget = target ?? {
    setBadgeCount: vi.fn(() => Promise.resolve()),
    setOverlayIcon: vi.fn(() => Promise.resolve()),
  };
  const timers: { run: () => void; ms: number; cancelled: boolean }[] = [];
  const deps: TaskbarBadgeDeps = {
    overlay: false,
    target: () => window,
    icon: vi.fn(() => Promise.resolve(ICON)),
    schedule: (run, ms) => {
      const timer = { run, ms, cancelled: false };
      timers.push(timer);
      return () => {
        timer.cancelled = true;
      };
    },
    ...overrides,
  };
  return {
    badge: createTaskbarBadge(deps),
    window,
    deps,
    timers,
    fire: async () => {
      for (const timer of timers.splice(0)) if (!timer.cancelled) timer.run();
      await flush();
    },
  };
}

describe("the dock or launcher badge (macOS and Linux)", () => {
  it("shows the count", async () => {
    const { badge, window, fire } = setup();
    badge.update(5);
    await fire();
    expect(window.setBadgeCount).toHaveBeenCalledWith(5);
    expect(window.setOverlayIcon).not.toHaveBeenCalled();
  });

  it("clears it when everything is read", async () => {
    const { badge, window, fire } = setup();
    badge.update(5);
    await fire();
    badge.update(0);
    await fire();
    expect(window.setBadgeCount).toHaveBeenLastCalledWith(undefined);
  });

  it("writes nothing for a badge that was never shown", async () => {
    const { badge, window, fire } = setup();
    badge.update(0);
    await fire();
    expect(window.setBadgeCount).not.toHaveBeenCalled();
  });

  it("waits for the last of a burst and writes it alone", async () => {
    const { badge, window, timers, fire } = setup();
    badge.update(1);
    badge.update(2);
    badge.update(3);
    expect(timers.filter((timer) => !timer.cancelled)).toHaveLength(1);
    expect(timers[0].ms).toBe(BADGE_DEBOUNCE_MS);
    await fire();
    expect(window.setBadgeCount).toHaveBeenCalledTimes(1);
    expect(window.setBadgeCount).toHaveBeenCalledWith(3);
  });

  it("writes nothing when the count came back to what is shown", async () => {
    const { badge, window, fire } = setup();
    badge.update(4);
    await fire();
    badge.update(6);
    badge.update(4);
    await fire();
    expect(window.setBadgeCount).toHaveBeenCalledTimes(1);
  });

  it("does not write the same count twice", async () => {
    const { badge, window, fire } = setup();
    badge.update(4);
    await fire();
    badge.update(4);
    await fire();
    expect(window.setBadgeCount).toHaveBeenCalledTimes(1);
  });

  it("keeps a whole, non-negative count", async () => {
    const { badge, window, fire } = setup();
    badge.update(2.9);
    await fire();
    expect(window.setBadgeCount).toHaveBeenLastCalledWith(2);
    badge.update(-4);
    await fire();
    expect(window.setBadgeCount).toHaveBeenLastCalledWith(undefined);
    badge.update(Number.NaN);
    await fire();
    expect(window.setBadgeCount).toHaveBeenCalledTimes(2);
  });

  it("writes what it last showed again on refresh", async () => {
    const { badge, window, fire } = setup();
    badge.update(5);
    await fire();
    badge.refresh();
    await fire();
    expect(window.setBadgeCount).toHaveBeenCalledTimes(2);
    expect(window.setBadgeCount).toHaveBeenLastCalledWith(5);
  });

  it("refreshes nothing when nothing is shown", async () => {
    const { badge, window, fire } = setup();
    badge.refresh();
    badge.update(4);
    badge.update(0);
    await fire();
    badge.refresh();
    await fire();
    expect(window.setBadgeCount).not.toHaveBeenCalled();
  });

  it("clears at once and forgets what was pending", async () => {
    const { badge, window, fire } = setup();
    badge.update(3);
    await fire();
    badge.update(9);
    badge.clear();
    await flush();
    expect(window.setBadgeCount).toHaveBeenLastCalledWith(undefined);
    await fire();
    expect(window.setBadgeCount).toHaveBeenCalledTimes(2);
  });

  it("clears nothing that was never shown", async () => {
    const { badge, window, fire } = setup();
    badge.clear();
    await fire();
    expect(window.setBadgeCount).not.toHaveBeenCalled();
  });

  it("does nothing without a native window", async () => {
    const { badge, fire } = setup({ target: () => null });
    badge.update(3);
    await expect(fire()).resolves.toBeUndefined();
  });

  it("swallows a refused call and goes on with the next", async () => {
    const setBadgeCount = vi
      .fn<BadgeTarget["setBadgeCount"]>()
      .mockRejectedValueOnce(new Error("no launcher API"))
      .mockResolvedValue(undefined);
    const { badge, fire } = setup({}, { setBadgeCount, setOverlayIcon: vi.fn() });
    badge.update(3);
    await fire();
    badge.update(4);
    await fire();
    expect(setBadgeCount).toHaveBeenCalledTimes(2);
    expect(setBadgeCount).toHaveBeenLastCalledWith(4);
  });
});

describe("the taskbar overlay icon (Windows)", () => {
  it("draws the count and sets it as the overlay", async () => {
    const { badge, window, deps, fire } = setup({ overlay: true });
    badge.update(7);
    await fire();
    expect(deps.icon).toHaveBeenCalledWith(7);
    expect(window.setOverlayIcon).toHaveBeenCalledWith(ICON);
    expect(window.setBadgeCount).not.toHaveBeenCalled();
  });

  it("draws the overlay anew on refresh", async () => {
    const { badge, window, deps, fire } = setup({ overlay: true });
    badge.update(7);
    await fire();
    badge.refresh();
    await fire();
    expect(deps.icon).toHaveBeenCalledTimes(2);
    expect(window.setOverlayIcon).toHaveBeenCalledTimes(2);
  });

  it("removes the overlay when everything is read", async () => {
    const { badge, window, fire } = setup({ overlay: true });
    badge.update(7);
    await fire();
    badge.update(0);
    await fire();
    expect(window.setOverlayIcon).toHaveBeenLastCalledWith(undefined);
  });

  it("keeps the overlay it has when the icon cannot be drawn", async () => {
    const { badge, window, fire } = setup({ overlay: true, icon: () => Promise.resolve(null) });
    badge.update(7);
    await fire();
    expect(window.setOverlayIcon).not.toHaveBeenCalled();
  });

  it("writes in order: a slow icon never lets a later clear overtake it", async () => {
    const order: string[] = [];
    let release: (icon: Image) => void = () => undefined;
    const slow = new Promise<Image>((resolve) => {
      release = resolve;
    });
    const window: BadgeTarget = {
      setBadgeCount: vi.fn(),
      setOverlayIcon: vi.fn((icon?: unknown) => {
        order.push(icon === undefined ? "clear" : "icon");
        return Promise.resolve();
      }),
    };
    const { badge, fire } = setup({ overlay: true, icon: () => slow }, window);
    badge.update(3);
    await fire();
    badge.update(0);
    await fire();
    expect(order).toEqual([]);
    release(ICON);
    await flush();
    expect(order).toEqual(["icon", "clear"]);
  });
});

describe("the helpers", () => {
  it("labels the overlay with the count, and 99+ past two digits", () => {
    expect(badgeLabel(1)).toBe("1");
    expect(badgeLabel(99)).toBe("99");
    expect(badgeLabel(100)).toBe("99+");
    expect(badgeLabel(4321)).toBe("99+");
  });

  it("uses the overlay icon on Windows only", () => {
    expect(usesOverlayIcon("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36")).toBe(true);
    expect(usesOverlayIcon("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15")).toBe(false);
    expect(usesOverlayIcon("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36")).toBe(false);
  });
});
