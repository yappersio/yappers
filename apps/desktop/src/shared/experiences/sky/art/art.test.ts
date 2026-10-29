import { describe, expect, it } from "vitest";

import { colorOnTokenRatio, parseLookTokens } from "../../../theme/contrastPairs";
import type { EmptyArtKind } from "../../../theme/decorSlots";
import type { LookId } from "../../../theme/experiences";
import { EMPTY_ART_KINDS } from "../../../ui/art/emptyArtKinds";
import { SKY_PALETTES } from "../palettes";
import { renderAvatar } from "./renderAvatar";
import { renderEmpty } from "./renderEmpty";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

const LOOKS = ["sky-light", "sky-dark"] as const satisfies readonly LookId[];
const SEEDS = Array.from({ length: 24 }, (_, index) => `space-${index}-${(index * 7919).toString(36)}`);

/** Every element the SVG opens (its node count). */
function elements(svg: string): string[] {
  return [...svg.matchAll(/<([a-zA-Z][\w-]*)/g)].map((match) => match[1]);
}

describe("Open Sky avatars", () => {
  it("colours a person by their account id, the same in every look", () => {
    const light = renderAvatar("account-1", "DA", "sky-light", 96);
    expect(renderAvatar("account-1", "DA", "sky-light", 96)).toBe(light);
    expect(renderAvatar("account-1", "DA", "sky-dark", 96)).toBe(light);
    const people = SKY_PALETTES["sky-light"].people;
    const used = new Set(SEEDS.map((seed) => people.findIndex((person) => renderAvatar(seed, "AB", "sky-light", 96).includes(person.a))));
    expect(used.size).toBeGreaterThan(6);
  });

  it("escapes the initials it sets", () => {
    expect(renderAvatar("x", "<&", "sky-light", 32)).toContain("&lt;&amp;");
  });
});

describe("Open Sky empty-state art", () => {
  it.each(LOOKS)("distinguishes the common empty screens in %s", (look) => {
    const kinds = ["no-messages-dm", "voice-empty", "blank-canvas", "no-results",
      "no-activity"] as const;
    expect(new Set(kinds.map((kind) => renderEmpty(kind, look, "panel"))).size)
      .toBe(kinds.length);
  });

  it.each(LOOKS)("draws every kind within 300 elements and without words in %s", (look) => {
    for (const kind of EMPTY_ART_KINDS as readonly EmptyArtKind[]) {
      for (const size of ["inline", "panel", "page"] as const) {
        const svg = renderEmpty(kind, look, size);
        expect(elements(svg).length).toBeLessThanOrEqual(300);
        expect(elements(svg)).not.toContain("text");
        expect(renderEmpty(kind, look, size)).toBe(svg);
      }
    }
  });
});

describe("Open Sky palettes", () => {
  it.each(LOOKS)("keeps every Space accent at 4.5:1 on the reading surface in %s", (look) => {
    const url = new URL(`../../../../styles/tokens/looks/${look}.css`, import.meta.url);
    const tokens = parseLookTokens(readFileSync(url, "utf8"));
    for (const accent of SKY_PALETTES[look].spaceAccents) {
      expect(colorOnTokenRatio(accent, "surface-reading", tokens)).toBeGreaterThanOrEqual(4.5);
    }
  });
});
