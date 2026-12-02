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
const CREATE_FORMS = readFileSync(
  new URL("../../styles/features/create-forms.css", import.meta.url),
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

// A squeezed fieldset column once broke "Channel type" into one letter per line, because the
// legend inherited the document's anywhere wrapping. The group's name is one line.
it("keeps a choice-card legend on one line instead of breaking it letter by letter", () => {
  expect(PRIMITIVES).toMatch(
    /\.hub-scope-choice-cards\.hub-part-label\s*\{[^}]*inline-size:\s*max-content[^}]*overflow-wrap:\s*normal[^}]*white-space:\s*nowrap/s,
  );
});

// The dialog's column can be squeezed (a narrow window or a measured layout); the kind cards
// then use one column, and the form keeps a readable minimum width, instead of two half-width
// cards whose labels and descriptions break into one letter per line.
it("keeps the channel kinds one column when the dialog column is squeezed", () => {
  expect(CREATE_FORMS).toMatch(
    /\[data-create-channel\][^{]*\.hub-scope-dialog\.hub-part-form\s*\{[^}]*min-inline-size:\s*11rem/s,
  );
  expect(CREATE_FORMS).toMatch(
    /@container \(min-width: 22rem\)\s*\{[^}]*grid-template-columns:\s*repeat\(2, minmax\(0, 1fr\)\)/s,
  );
});
