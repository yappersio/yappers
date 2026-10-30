import { describe, expect, it } from "vitest";
import { distinct, PlanetAtlas, planetParams } from "./planets";
import { EMPTY_ART_KINDS } from "../../../ui/art/emptyArtKinds";
import { renderEmpty } from "./renderEmpty";
import { renderAvatar } from "./renderAvatar";

const ids = Array.from({ length: 48 }, (_, i) => `threshold-space-${i}`);

describe("Threshold planets", () => {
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
  it("keeps variants through cache eviction and releases them on teardown", () => {
    const atlas = new PlanetAtlas(2), subset = ids.slice(0, 5);
    const initial = atlas.dock(subset);
    expect(atlas.size).toBe(2);
    expect(atlas.dock([...subset].reverse())).toEqual(new Map([...initial].reverse()));
    atlas.clear();
    expect(atlas.size).toBe(0);
    expect(atlas.dock(subset)).toEqual(initial);
    const cached = new PlanetAtlas();
    const first = cached.dock(subset);
    for (const [id, mark] of cached.dock(subset)) expect(mark).toBe(first.get(id));
  });
  it("remembers a cached returning Space before its next eviction", () => {
    const atlas = new PlanetAtlas(2), original = atlas.dock(ids);
    const candidate = [...original].find(([, mark]) => mark.variant > 0)!;
    const [id] = candidate, others = ids.filter(value => value !== id);
    atlas.dock([...others, id]);
    const neighbour = others[others.length - 1];
    atlas.dock([neighbour]);
    const returning = atlas.dock([neighbour, id]).get(id)!;
    atlas.dock([id, ...others]);
    const regenerated = atlas.dock([id, ...others]).get(id)!;
    expect(regenerated.variant).toBe(returning.variant);
    expect(regenerated.path).toBe(returning.path);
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
  it("draws every empty-state family without image assets or filters", () => {
    const art = EMPTY_ART_KINDS.map(kind => renderEmpty(kind, "terminal-dark", "inline"));
    expect(new Set(art).size).toBe(7);
    for (const svg of art) {
      expect(svg).toContain('width="48"');
      expect(svg).toContain('shape-rendering="crispEdges"');
      expect(svg).not.toMatch(/filter|image|http(?!:\/\/www.w3.org)/);
    }
  });
  it("renders repeatable binary portraits with the supplied paint", () => {
    const svg = renderAvatar("deniz", "DA", "terminal-dark", 64,
      { ink: "#0b1020", paper: "#ffcc66" });
    expect(svg).toContain('fill="#ffcc66"');
    expect(svg).toContain('shape-rendering="crispEdges"');
    expect(svg).not.toContain("filter");
    expect(svg).toBe(renderAvatar("deniz", "DA", "terminal-dark", 64,
      { ink: "#0b1020", paper: "#ffcc66" }));
  });
});
