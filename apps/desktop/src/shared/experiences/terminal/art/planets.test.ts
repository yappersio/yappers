import { describe, expect, it } from "vitest";
import { distinct, PlanetAtlas, planetParams } from "./planets";
import { EMPTY_ART_KINDS } from "../../../ui/art/emptyArtKinds";
import { renderEmpty } from "./renderEmpty";
import { renderAvatar } from "./renderAvatar";

import { dockLayout, planetAtlas } from "../decor/planetLayout";

const ids = Array.from({ length: 48 }, (_, i) => `threshold-space-${i}`);

describe("Threshold planets", () => {
  it("publishes collision replacements to a header that mounted before the dock", () => {
    const singles = ids.map(id => planetAtlas.single("header-first", id));
    const marks = planetAtlas.prepare("header-first", ids);
    expect(singles.some((mark, i) => mark !== marks.get(ids[i]))).toBe(true);
    dockLayout.setState({ account: "header-first", marks });
    for (const id of ids) expect(dockLayout.getState().marks.get(id))
      .toBe(planetAtlas.single("header-first", id));
  });
  it("is deterministic, binary and distinct from each of the preceding eight marks", () => {
    const marks = [...new PlanetAtlas().dock(ids).values()];
    expect(new PlanetAtlas().dock(ids)).toEqual(new PlanetAtlas().dock(ids));
    marks.forEach((mark, i) => {
      expect(new Set(mark.pixels)).toEqual(new Set([0, 255]));
      expect(mark.pixels.filter(Boolean).length).toBeGreaterThan(40);
      for (const previous of marks.slice(Math.max(0, i - 8), i)) {
        expect(distinct(mark, previous)).toBe(true);
      }
    });
    for (const key of ["surface", "dither", "kind"] as const) {
      expect(new Set(marks.map(mark => mark.params[key])).size)
        .toBe(key === "surface" ? 6 : key === "dither" ? 4 : 3);
    }
    expect(new Set(marks.map(mark => mark.params.moons.length)).size).toBe(4);
    expect(new Set(marks.map(mark => mark.params.rings)).size).toBe(4);
  });
  it("bounds the LRU and reuses retained marks through reorder and remount", () => {
    const atlas = new PlanetAtlas(2), subset = ids.slice(0, 2);
    const initial = atlas.dock(subset);
    expect(atlas.dock([...subset].reverse())).toEqual(new Map([...initial].reverse()));
    expect(atlas.peek(subset[0])).toBe(initial.get(subset[0]));
    atlas.dock(ids.slice(2, 4));
    expect(atlas.size).toBe(2);
    expect(atlas.peek(subset[0])).toBeUndefined();
  });
  it("prepares once per order, retains snapshots on remount and isolates accounts", () => {
    const cache = new PlanetAtlas();
    const prepared = cache.prepare("a", ids), first = cache.read("a", ids[0]);
    expect(cache.prepare("a", [...ids])).toBe(prepared);
    expect(cache.read("a", ids[0])).toBe(first);
    expect(cache.prepare("a", ids)).toBe(prepared);
    cache.prepare("b", ids);
    expect(cache.read("a", ids[0])).toBeUndefined();
    expect(cache.read("b", ids[0])).not.toBe(first);
  });
  it("prepares single header marks without replacing the dock snapshot", () => {
    const cache = new PlanetAtlas(), dock = cache.prepare("a", ids);
    expect(cache.single("a", ids[0])).toBe(dock.get(ids[0]));
    const extra = cache.single("a", "outside-the-dock");
    expect(cache.prepare("a", [...ids])).toBe(dock);
    expect(cache.single("a", "outside-the-dock")).toBe(extra);
    cache.single("b", ids[0]);
    expect(cache.read("a", ids[0])).toBeUndefined();
  });
  it("rejects new neighbours introduced by a reordered dock", () => {
    const atlas = new PlanetAtlas();
    atlas.dock(ids);
    const reordered = [...atlas.dock([...ids].reverse()).values()];
    reordered.forEach((mark, i) => {
      for (const previous of reordered.slice(Math.max(0, i - 8), i)) {
        expect(distinct(mark, previous)).toBe(true);
      }
    });
  });
  it("mixes adjacent/adversarial ids instead of producing consecutive lookalikes", () => {
    const adjacent = Array.from({ length: 48 }, (_, i) => "0".repeat(60) + i.toString(16));
    const marks = new PlanetAtlas().dock(adjacent);
    expect(new Set([...marks.values()].map(mark => mark.path)).size).toBe(48);
    expect(planetParams("Eşik")).toEqual(planetParams("Eşik"));
    expect(planetParams("Eşik")).not.toEqual(planetParams("Esik"));
  });
  it("covers the empty-state families and gives different people different portraits", () => {
    expect(new Set(EMPTY_ART_KINDS.map(kind => renderEmpty(kind, "terminal-dark", "inline"))).size)
      .toBe(7);
    expect(renderAvatar("deniz", "DA", "terminal-dark", 64))
      .not.toBe(renderAvatar("aiko", "AT", "terminal-dark", 64));
  });
});
