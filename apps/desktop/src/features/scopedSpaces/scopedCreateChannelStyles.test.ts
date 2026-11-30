import { expect, it, vi } from "vitest";

const { readFileSync } = await vi.importActual<{ readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
const RECIPE = readFileSync(
  new URL("../../styles/tokens/recipes/components-primitives.css", import.meta.url),
  "utf8",
);
const PRIMITIVES = readFileSync(
  new URL("../../styles/components/primitives.css", import.meta.url),
  "utf8",
);

// The checked card's accent frame is drawn by the item's ::after; its component token must be
// declared on the same part, or every look's selection ring is transparent (2026-11-29).
it("declares the checked ChoiceCard's frame on the card itself", () => {
  expect(RECIPE).toMatch(
    /\.hub-scope-choice-cards\.hub-part-item\s*\{[^}]*--hub-shadow-components-primitives-10:\s*inset 0 0 0 2px var\(--hub-accent\)/s,
  );
  expect(PRIMITIVES).toContain('.hub-scope-choice-cards.hub-part-item[data-state="checked"]::after');
});
