import { afterEach, describe, expect, it, vi } from "vitest";

import { createWorldHandle, retireCanceledSpare } from "./worldSlots";
import { portalStore } from "./portalStore";

afterEach(() => portalStore.setState({phase:"idle"}));

function slot() {
  return {
    setAttribute: vi.fn(),
    getBoundingClientRect: () => { throw new Error("spare release must not read layout"); },
  } as unknown as HTMLElement;
}

describe("world spare ownership", () => {
  it("a canceled local owner yields the exact back to a preparing portal and rejects stale/front cleanup", () => {
    const a = slot();
    const b = slot();
    const clear = vi.fn();
    const world = createWorldHandle([a, b], { clearSpare: clear });
    portalStore.setState({phase:"preparing"});
    expect(retireCanceledSpare(world, b, () => true)).toBe(false);
    portalStore.setState({phase:"idle"});
    expect(retireCanceledSpare(world, a, () => true)).toBe(false);
    expect(retireCanceledSpare(world, b, () => false)).toBe(false);
    expect(clear).not.toHaveBeenCalled();
    expect(retireCanceledSpare(world, b, () => true)).toBe(true);
    expect(clear).toHaveBeenCalledExactlyOnceWith(b);
  });
  it("swaps references without releasing, then clears only the exact retired back", () => {
    const a = slot();
    const b = slot();
    const clear = vi.fn();
    const world = createWorldHandle([a, b], { clearSpare: clear });
    world.swap();
    expect(clear).not.toHaveBeenCalled();
    expect(world.slotA()).toBe(b);
    expect(world.slotB()).toBe(a);
    world.clearSpare?.(b);
    expect(clear).not.toHaveBeenCalled();
    world.clearSpare?.(a);
    expect(clear).toHaveBeenCalledExactlyOnceWith(a);
  });

  it("a chained swap makes a delayed old spare release ineligible", () => {
    const a = slot();
    const b = slot();
    const clear = vi.fn();
    const world = createWorldHandle([a, b], { clearSpare: clear });
    const retired = world.slotA();
    world.swap();
    world.swap();
    world.clearSpare?.(retired);
    expect(clear).not.toHaveBeenCalled();
    expect(world.slotA()).toBe(a);
    world.clearSpare?.();
    expect(clear).toHaveBeenCalledExactlyOnceWith(b);
  });
});
