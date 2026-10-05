import { describe, expect, it } from "vitest";

import { colorOnTokenRatio, parseLookTokens } from "../../../theme/contrastPairs";
import { EMPTY_ART_KINDS } from "../../../ui/art/emptyArtKinds";
import { derivePlace } from "../../../ui/art/placeModel";
import { fnv1a32 } from "../../../ui/art/seed";
import { NIGHT_LINES, NIGHT_PALETTE, NIGHT_PEOPLE, lineColor, personOf } from "../palettes";
import { renderAvatar } from "./renderAvatar";
import { renderEmpty } from "./renderEmpty";
import { drawnSvg, framingOf, placeBox, renderPlace } from "./renderPlace";
import { renderThumb } from "./renderThumb";

const seeds = Array.from({ length: 40 }, (_, index) => `space-${index}`);

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

/** Elements in an SVG string (every opening tag). */
function elements(svg: string): number {
  return (svg.match(/<[a-zA-Z]/g) ?? []).length;
}

describe("Night Transit art (design-system 11.6 to 11.8)", () => {
  it("draws the same city for the same place, and different cities for different places", () => {
    const model = derivePlace({ kind: "generated", seed: "space-3", variant: 0 });
    expect(renderPlace(model, "night-dark", { w: 1440, h: 900 })).toBe(
      renderPlace(derivePlace({ kind: "generated", seed: "space-3", variant: 0 }), "night-dark", { w: 1440, h: 900 }),
    );
    const other = derivePlace({ kind: "generated", seed: "space-4", variant: 0 });
    expect(renderPlace(other, "night-dark", { w: 1440, h: 900 })).not.toBe(
      renderPlace(model, "night-dark", { w: 1440, h: 900 }),
    );
  });

  it("keeps worlds within 1,200 elements and thumbnails within 400", () => {
    for (const seed of seeds) {
      for (const variant of [0, 1, 2, 3] as const) {
        const model = derivePlace({ kind: "generated", seed, variant });
        expect(elements(renderPlace(model, "night-dark", { w: 1920, h: 1080 }))).toBeLessThanOrEqual(1_200);
        expect(elements(renderThumb(model, "night-dark", 256))).toBeLessThanOrEqual(400);
      }
    }
  });

  it("draws no words into places, thumbnails or empty states", () => {
    const model = derivePlace({ kind: "generated", seed: "space-1", variant: 0 });
    expect(renderPlace(model, "night-dark", { w: 1440, h: 900 })).not.toMatch(/<text/);
    expect(drawnSvg(model, true)).not.toMatch(/<text/);
    for (const kind of EMPTY_ART_KINDS) {
      for (const size of ["inline", "panel", "page"] as const) {
        const svg = renderEmpty(kind, "night-dark", size);
        expect(svg).not.toMatch(/<text/);
        expect(elements(svg)).toBeLessThanOrEqual(300);
      }
    }
  });

  it("sizes empty-state art to its box", () => {
    expect(renderEmpty("no-spaces", "night-dark", "inline")).toMatch(/width="48" height="48"/);
    expect(renderEmpty("error", "night-dark", "page")).toMatch(/width="200" height="200"/);
  });

  it("paints avatars from the person palette with the initials only", () => {
    for (const seed of seeds) {
      const svg = renderAvatar(seed, "AD", "night-dark", 72);
      const person = personOf(seed);
      expect(NIGHT_PEOPLE).toContain(person);
      expect(svg).toContain(`stop-color="${person.a}"`);
      expect(svg).toContain(`stop-color="${person.b}"`);
      expect(svg.match(/<text/g)).toHaveLength(1);
      expect(svg).toContain(">AD</text>");
    }
    expect(renderAvatar("x", "<&>", "night-dark", 24)).toContain("&lt;&amp;&gt;");
  });

  it("gives a person the unsalted index the timeline's name colours use, so a name and its avatar pair", () => {
    for (const seed of seeds) expect(personOf(seed)).toBe(NIGHT_PEOPLE[fnv1a32(seed) % NIGHT_PEOPLE.length]);
  });

  it("keeps every name colour and every line colour readable as text on the reading surface (7.8)", () => {
    const url = new URL("../../../../styles/tokens/looks/night-dark.css", import.meta.url);
    const tokens = parseLookTokens(readFileSync(url, "utf8"));
    for (const person of NIGHT_PEOPLE) {
      expect(colorOnTokenRatio(person.ink, "surface-reading", tokens)).toBeGreaterThanOrEqual(4.5);
    }
    for (const line of NIGHT_PALETTE.spaceAccents) {
      expect(colorOnTokenRatio(line, "surface-reading", tokens)).toBeGreaterThanOrEqual(4.5);
    }
  });

  it("keeps line identity independent from the selected catalog image", () => {
    expect(lineColor("any", { kind: "catalog", id: "city-copenhagen" })).toBe(lineColor("any", { kind: "catalog", id: "city-istanbul" }));
    expect(NIGHT_LINES.slice(2)).toContain(lineColor("any", { kind: "catalog", id: "city-istanbul" }));
    for (const seed of seeds) {
      const line = lineColor(seed, { kind: "generated", seed, variant: 0 });
      expect(NIGHT_LINES.slice(2)).toContain(line);
      expect(lineColor(seed, { kind: "generated", seed, variant: 0 })).toBe(line);
    }
  });

  it("frames a place like the mockup's <Place>: covering its box, the focus centred and clamped", () => {
    const world = placeBox(1440, 900, framingOf({ kind: "catalog", id: "city-copenhagen" }, "world"));
    expect(world.height).toBe(900);
    expect(world.width).toBeCloseTo(1607.77, 1);
    expect(world.left).toBeCloseTo(-83.88, 1);
    expect(world.top).toBe(0);
    const port = placeBox(28, 28, framingOf({ kind: "catalog", id: "city-copenhagen" }, "port"));
    expect(port.height).toBeCloseTo(28, 5);
    expect(port.left).toBeLessThanOrEqual(0);
    expect(port.left + port.width).toBeGreaterThanOrEqual(28);
    expect(port.top + port.height).toBeGreaterThanOrEqual(28);
  });
});
