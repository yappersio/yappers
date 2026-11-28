import { afterEach, describe, expect, it, vi } from "vitest";

import {
  POKE_COOLDOWN_MS,
  clearPokeCooldownsForTest,
  pokeCooldownKey,
  pokeCooldownRemainingMs,
  pokeCooldownTimerActiveForTest,
  startPokeCooldown,
  subscribePokeCooldownForTest,
} from "./pokeCooldown";

afterEach(() => {
  clearPokeCooldownsForTest();
  vi.useRealTimers();
});

describe("poke cooldown", () => {
  it("runs thirty seconds per friend and not for another friend", () => {
    const key = pokeCooldownKey("a".repeat(64), "b".repeat(64));
    expect(pokeCooldownRemainingMs(key, 1_000)).toBe(0);
    startPokeCooldown(key, 1_000);
    expect(pokeCooldownRemainingMs(key, 1_000)).toBe(POKE_COOLDOWN_MS);
    expect(pokeCooldownRemainingMs(key, 31_000)).toBe(0);
    expect(pokeCooldownRemainingMs(`${key}:other`, 2_000)).toBe(0);
  });

  it("keeps no timer once the cooldown has passed", () => {
    vi.useFakeTimers();
    const key = pokeCooldownKey("a".repeat(64), "b".repeat(64));
    const unsubscribe = subscribePokeCooldownForTest(() => undefined);
    startPokeCooldown(key, performance.now(), 100);
    expect(pokeCooldownTimerActiveForTest()).toBe(true);
    vi.advanceTimersByTime(101);
    expect(pokeCooldownTimerActiveForTest()).toBe(false);
    unsubscribe();
  });
});
