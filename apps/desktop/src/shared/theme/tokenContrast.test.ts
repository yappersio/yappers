import { describe, expect, it } from "vitest";

import {
  CONTRAST_PAIRS,
  colorOnTokenRatio,
  evaluateContrastPairs,
  parseLookTokens,
  type PairResult,
} from "./contrastPairs";
import { BUILT_IN_THEMES } from "./builtInThemes";
import { LOOK_IDS, type LookId } from "./experiences";
import { validateTheme } from "./themeData";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

function lookTokens(look: LookId): Record<string, string> {
  const url = new URL(`../../styles/tokens/looks/${look}.css`, import.meta.url);
  return parseLookTokens(readFileSync(url, "utf8"));
}

const RESULTS = new Map<LookId, PairResult[]>(
  LOOK_IDS.map((look) => [look, evaluateContrastPairs(lookTokens(look))]),
);

describe("contrast pairs (design-system Appendix A)", () => {
  it("the list has 151 pairs per look, 1,510 checks in all", () => {
    const perLook = CONTRAST_PAIRS.reduce(
      (count, family) =>
        count + family.backgrounds.length * (family.alternatives === true ? 1 : family.foregrounds.length),
      0,
    );
    expect(perLook).toBe(151);
    let total = 0;
    for (const results of RESULTS.values()) total += results.length;
    expect(total).toBe(151 * LOOK_IDS.length);
  });

  for (const look of LOOK_IDS) {
    it(`${look} meets every floor`, () => {
      const failures = RESULTS.get(look)!
        .filter((result) => result.ratio !== null && result.ratio < result.floor)
        .map((result) => `${result.fg} on ${result.bg}: ${result.ratio!.toFixed(2)} < ${result.floor}`);
      expect(failures).toEqual([]);
    });
  }

  for (const { id, theme } of BUILT_IN_THEMES) {
    it(`built-in theme ${id} meets the complete contrast contract`, () => {
      const result = validateTheme(theme, lookTokens("terminal-dark"));
      expect(result.ok ? [] : [result.error]).toEqual([]);
    });
  }

  it("Threshold's selected text stands out from the page and stays readable", () => {
    const base = lookTokens("terminal-dark");
    const colours = [base, ...BUILT_IN_THEMES.filter(({ theme }) => theme.base === "terminal").map(({ theme }) => ({
      ...base,
      ...Object.fromEntries(Object.entries(theme.colours).map(([name, value]) => [name.replace(/^--hub-/u, ""), value])),
    }))];
    expect(colours.length).toBeGreaterThan(1);
    for (const tokens of colours) {
      expect(colorOnTokenRatio(tokens["selection-bg"], "surface-reading", tokens)).toBeGreaterThan(2.4);
      expect(colorOnTokenRatio(tokens["text-body"], "selection-bg", tokens)).toBeGreaterThan(4.5);
    }
  });

  it("prints the values table", () => {
    const rows = RESULTS.get(LOOK_IDS[0])!.map((result, index) => {
      const values = LOOK_IDS.map((look) => {
        const ratio = RESULTS.get(look)![index].ratio;
        return ratio === null ? "  -  " : ratio.toFixed(2).padStart(5);
      });
      return `${`${result.fg} on ${result.bg}`.padEnd(64)} ${values.join(" ")}`;
    });
    console.log([`${"pair".padEnd(64)} ${LOOK_IDS.map((look) => look.slice(0, 5).padStart(5)).join(" ")}`, ...rows].join("\n"));
    expect(rows).toHaveLength(151);
  });

  it("measures a palette colour against a look for theme packs", () => {
    const tokens = lookTokens("sky-light");
    expect(colorOnTokenRatio(tokens["text-primary"], "surface-reading", tokens)).toBeGreaterThan(15);
  });
});
