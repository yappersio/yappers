import { describe, expect, it } from "vitest";

import { colorOnTokenRatio, parseLookTokens } from "../../../theme/contrastPairs";
import { EMPTY_ART_KINDS } from "../../../ui/art/emptyArtKinds";
import { fnv1a32 } from "../../../ui/art/seed";
import { HORIZON_ACCENTS, HORIZON_PEOPLE, personPalette } from "../palettes";
import { renderAvatar } from "./renderAvatar";
import { renderEmpty } from "./renderEmpty";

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

describe("Horizon art (design-system 11.6 to 11.8)", () => {
  it("draws no words into empty states", () => {
    for (const kind of EMPTY_ART_KINDS) {
      for (const size of ["inline", "panel", "page"] as const) {
        const svg = renderEmpty(kind, "horizon-dark", size);
        expect(svg).not.toMatch(/<text/);
        expect(elements(svg)).toBeLessThanOrEqual(300);
      }
    }
  });

  it("sizes empty-state art to its box", () => {
    expect(renderEmpty("no-spaces", "horizon-dark", "inline")).toMatch(/width="48" height="48"/);
    expect(renderEmpty("error", "horizon-dark", "page")).toMatch(/width="200" height="200"/);
  });

  it("paints avatars from the person gradients with the initials only", () => {
    for (const seed of seeds) {
      const svg = renderAvatar(seed, "AD", "horizon-dark", 36);
      const person = personPalette(fnv1a32(seed));
      expect(HORIZON_PEOPLE).toContain(person);
      expect(svg).toContain(`stop-color="${person.a}"`);
      expect(svg).toContain(`stop-color="${person.b}"`);
      expect(svg.match(/<text/g)).toHaveLength(1);
      expect(svg).toContain(">AD</text>");
    }
    expect(renderAvatar("x", "<&>", "horizon-dark", 24)).toContain("&lt;&amp;&gt;");
  });

  it("keeps every Space accent readable as text on the smoked glass's solid twin (7.8)", () => {
    const url = new URL("../../../../styles/tokens/looks/horizon-dark.css", import.meta.url);
    const tokens = parseLookTokens(readFileSync(url, "utf8"));
    for (const accent of HORIZON_ACCENTS) {
      expect(colorOnTokenRatio(accent, "surface-reading-solid", tokens)).toBeGreaterThanOrEqual(4.5);
    }
  });
});
