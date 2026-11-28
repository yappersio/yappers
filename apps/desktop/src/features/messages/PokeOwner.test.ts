import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { flashShell, POKE_FLASH_SELECTOR } from "./PokeOwner";

function shell(): HTMLElement {
  const attributes = new Map<string, string>();
  return {
    dataset: {
      get pokeFlash() {
        return attributes.get("data-poke-flash");
      },
      set pokeFlash(value: string | undefined) {
        if (value === undefined) attributes.delete("data-poke-flash");
        else attributes.set("data-poke-flash", value);
      },
    },
    offsetWidth: 1,
    removeAttribute(name: string) {
      if (name === "data-poke-flash") attributes.delete(name);
    },
  } as unknown as HTMLElement;
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("the received-poke window effect", () => {
  it("animates the inner layout, never the shell root that holds fixed overlays", () => {
    expect(POKE_FLASH_SELECTOR).toBe('[data-scope="shell"][data-part="layout"]');
  });

  it("shakes the app root for 400 ms and removes the state", () => {
    const root = shell();
    flashShell("shake", root);
    expect(root.dataset.pokeFlash).toBe("shake");
    vi.advanceTimersByTime(399);
    expect(root.dataset.pokeFlash).toBe("shake");
    vi.advanceTimersByTime(1);
    expect(root.dataset.pokeFlash).toBeUndefined();
  });

  it("restarts rather than stacking when another poke lands", () => {
    const root = shell();
    flashShell("shake", root);
    vi.advanceTimersByTime(200);
    flashShell("shake", root);
    vi.advanceTimersByTime(200);
    expect(root.dataset.pokeFlash).toBe("shake");
    vi.advanceTimersByTime(200);
    expect(root.dataset.pokeFlash).toBeUndefined();
  });

  it("uses the glow under reduced motion", () => {
    const root = shell();
    flashShell("glow", root);
    expect(root.dataset.pokeFlash).toBe("glow");
  });
});
