import { describe, expect, it, vi } from "vitest";

import type { TextureCache } from "../../../theme/themePack";
import { createWorldHandle, retireCanceledSpare } from "../../../ui/portal/worldSlots";
import { clearWorldSlot, paintWorldSlot, skyTextureKey, slotPainted, slotShows, worldSlotGeneration } from "./layers";

function canvas() {
  const filters: string[] = [];
  const context = { filter: "none", drawImage: vi.fn(() => filters.push(context.filter)) };
  const node = { width: 0, height: 0, getContext: () => context };
  return { node: node as unknown as HTMLCanvasElement, context, filters };
}

function fixture() {
  const place = canvas();
  const soft = canvas();
  const slot = {
    setAttribute: vi.fn(),
    querySelector: (selector: string) => selector.includes('"place"') ? place.node : soft.node,
    querySelectorAll: () => [place.node, soft.node],
  } as unknown as HTMLElement;
  const original = { width: 144, height: 80, close: vi.fn() } as unknown as ImageBitmap;
  const textures = { get: () => original } as unknown as TextureCache;
  return { place, soft, slot, original, textures };
}

describe("Sky retired world pixels", () => {
  it("A→local B fade→cached A retires B backing without touching front A", () => {
    const a = fixture();
    const b = fixture();
    const world = createWorldHandle([a.slot, b.slot], {clearSpare:clearWorldSlot});
    paintWorldSlot(a.slot, "A", a.textures, 2);
    paintWorldSlot(b.slot, "B", b.textures, 2);
    const generation = worldSlotGeneration(b.slot);
    // The next local effect returns immediately because A remains the cached front.
    expect(slotShows(world.slotA(), "A")).toBe(true);
    expect(retireCanceledSpare(world, b.slot, () => worldSlotGeneration(b.slot) === generation && slotShows(b.slot, "B"))).toBe(true);
    expect([b.place.node.width, b.place.node.height, b.soft.node.width, b.soft.node.height]).toEqual([0, 0, 0, 0]);
    expect(slotPainted(b.slot)).toBe(false);
    expect(slotShows(a.slot, "A")).toBe(true);
    expect([a.place.node.width, a.place.node.height]).toEqual([144, 80]);
    expect(a.original.close).not.toHaveBeenCalled();
    expect(b.original.close).not.toHaveBeenCalled();
  });

  it("a newer same-key B preparation claims the pixels before the cached fast path", () => {
    const a = fixture();
    const b = fixture();
    const world = createWorldHandle([a.slot, b.slot], {clearSpare:clearWorldSlot});
    paintWorldSlot(b.slot, "B", b.textures, 2);
    const old = worldSlotGeneration(b.slot);
    paintWorldSlot(b.slot, "B", b.textures, 2);
    expect(worldSlotGeneration(b.slot)).toBeGreaterThan(old);
    expect(retireCanceledSpare(world, b.slot, () => worldSlotGeneration(b.slot) === old)).toBe(false);
    expect(slotShows(b.slot, "B")).toBe(true);
    expect([b.place.node.width, b.place.node.height]).toEqual([144, 80]);
    expect(b.place.context.drawImage).toHaveBeenCalledTimes(1);
  });
  it("clears both owned backings and the fingerprint so A→B→A repaints", () => {
    const { slot, place, soft, textures, original } = fixture();
    expect(paintWorldSlot(slot, "A", textures, 2)).toBe(true);
    expect(paintWorldSlot(slot, "B", textures, 2)).toBe(true);
    clearWorldSlot(slot);
    expect(slotPainted(slot)).toBe(false);
    expect(slotShows(slot, "B")).toBe(false);
    expect([place.node.width, place.node.height, soft.node.width, soft.node.height]).toEqual([0, 0, 0, 0]);
    expect(paintWorldSlot(slot, "A", textures, 2)).toBe(true);
    expect(place.context.drawImage).toHaveBeenCalledTimes(3);
    expect([place.node.width, place.node.height]).toEqual([144, 80]);
    expect(original.close).not.toHaveBeenCalled();
  });

  it("the soft source blur uses capped world DPR while preserving its crop", () => {
    const { slot, soft, textures } = fixture();
    paintWorldSlot(slot, "A", textures, 2);
    expect(soft.filters).toEqual(["blur(2.3px) saturate(0.92)"]);
    expect([soft.node.width, soft.node.height]).toEqual([72, 23]);
  });
});

describe("Sky portal texture keys", () => {
  it("caps the texture ratio at 1 and keeps lower ratios", () => {
    const portal = skyTextureKey("sky-veil", "sky-dark", 2);
    expect(portal).toBe("sky-dark|sky-veil|sky|2600x1000@1");
    expect(portal).toBe(skyTextureKey("sky-veil", "sky-dark", 1.5));
    expect(skyTextureKey("sky-veil", "sky-dark", 0.75)).toBe("sky-dark|sky-veil|sky|1950x750@0.75");
  });
});
