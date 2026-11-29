import { describe, expect, it } from "vitest";

import {
  EXPERIENCE_IDS,
  LOOK_IDS,
  LOOKS,
  type ExperienceId,
} from "./experiences";
import { getThemePack, packFonts } from "./packRegistry";

const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

const importsUrl = new URL("../../styles/imports/", import.meta.url);

function entryFor(id: ExperienceId): string {
  return readFileSync(new URL(`${id}.css`, importsUrl), "utf8");
}

describe("pack manifests", () => {
  it("is the single source of the look tables", () => {
    expect(EXPERIENCE_IDS).toEqual(["sky", "night", "lens", "horizon", "pixel", "relay", "terminal"]);
    expect(LOOK_IDS).toHaveLength(10);
    for (const experience of EXPERIENCE_IDS) {
      const pack = getThemePack(experience);
      expect(pack.id).toBe(experience);
      expect(pack.looks.map((look) => look.id)).toEqual(
        LOOK_IDS.filter((look) => LOOKS[look].experience === experience),
      );
      expect(pack.looks.every((look) => LOOKS[look.id].scheme === look.scheme)).toBe(true);
      expect(pack.fonts.length).toBeGreaterThan(0);
      expect(packFonts(experience)).toEqual(pack.fonts);
    }
  });

  it("gives every look a style entry that imports its own tokens and shell", () => {
    for (const experience of EXPERIENCE_IDS) {
      const source = entryFor(experience);
      const lookTokens = [...source.matchAll(/tokens\/looks\/([a-z-]+)\.css/g)]
        .map((match) => match[1]!)
        .sort();
      const expectedLooks = getThemePack(experience).looks.map((look) => look.id).sort();
      expect(lookTokens, `${experience}.css look tokens`).toEqual(expectedLooks);
      expect(source).toContain(`tokens/experiences/${experience}.css`);
      expect(source).toContain(`skins/shell-${experience}.css`);
    }
  });

  it("gives every pack its own traffic, loader and member panel art", async () => {
    // Seven lazy decor kits, loaded together. The time goes to transforming
    // their modules on first import (4-10 s alone on the dev PC), so a loaded
    // full run, where every worker transforms at once, once passed 15 s. Keep
    // every assertion and give the cold aggregate import a full minute.
    const packs = await Promise.all(EXPERIENCE_IDS.map(async (experience) => {
      const pack = getThemePack(experience);
      return { experience, pack, decor: await pack.decor() };
    }));
    for (const { experience, pack, decor } of packs) {
      expect(decor.TrafficArt, `${experience} TrafficArt`).toBeTypeOf("function");
      expect(decor.LoaderArt, `${experience} LoaderArt`).toBeTypeOf("function");
      expect(pack.memberPanel.metrics.row).toBeGreaterThan(0);
    }
  }, 60_000);
});
