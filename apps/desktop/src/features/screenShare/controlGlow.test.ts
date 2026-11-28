import { describe, expect, it } from "vitest";

const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

import { LOOK_IDS } from "../../shared/theme/experiences";

/**
 * The glow takes its colour from the look's warning token (`--hub-warning`), so every look the app
 * can show has it: the overlay window is a separate page and receives the resolved colour from the
 * main page, which cannot invent one.
 */
describe("the control glow's look token", () => {
  it("is defined by every look", () => {
    expect(LOOK_IDS.length).toBeGreaterThan(0);
    for (const look of LOOK_IDS) {
      const css = readFileSync(
        new URL(`../../styles/tokens/looks/${look}.css`, import.meta.url),
        "utf8",
      );
      expect(css, look).toMatch(/--hub-warning:\s*\S/);
    }
  });
});
