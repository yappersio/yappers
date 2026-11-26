import { describe, expect, it } from "vitest";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

// The states of the switcher's create and join buttons in the looks that draw them with words
// (owner 2026-09-30): each button has a hover, a pressed and a focus state of its own, Relay's
// dashed "+ JOIN" tile is gone, and a button's glyph sits on its label's middle.

function stylesheet(name: string): string {
  return readFileSync(new URL(`../../styles/${name}`, import.meta.url), "utf8");
}

const RELAY = stylesheet("skins/shell-relay.css");
const RELAY_CUT = stylesheet("skins/relay-cut-corner.css");
const DOCK_ACTIONS = stylesheet("skins/dock-actions.css");
const PIXEL = stylesheet("skins/shell-pixel.css");
const PRIMITIVES = stylesheet("components/primitives.css");

/** The declarations of every rule whose selector holds `selector`, comments left out. */
function rules(css: string, selector: string): string[] {
  const bare = css.replace(/\/\*[\s\S]*?\*\//gu, "");
  return [...bare.matchAll(/([^{}]+)\{([^{}]*)\}/gu)]
    .filter((rule) => rule[1].replace(/\s+/gu, " ").includes(selector))
    .map((rule) => rule[2].replace(/\s+/gu, " ").trim());
}

const RELAY_BUTTON = '.hub-part-item[data-door="action"]';
const PIXEL_ACTION = ':is([data-kind="create"], [data-kind="join"])';

describe("Relay's create and join buttons", () => {
  it("have a hover, a pressed and a focus state each, of their own", () => {
    expect(rules(RELAY, `${RELAY_BUTTON}:hover`).join(" ")).toContain("color: var(--hub-accent)");
    expect(rules(RELAY, `${RELAY_BUTTON}:active`).join(" ")).toContain(
      "background: var(--hub-accent)",
    );
    expect(rules(RELAY, `${RELAY_BUTTON}:focus-visible`).join(" ")).toContain(
      "border-color: transparent",
    );
    // The doors' focus ring is drawn on the button's ::after, so the ring is the same as theirs.
    expect(
      rules(RELAY_CUT, ".hub-part-item[data-door]:focus-visible").join(" ").replace(/\s/gu, ""),
    ).toContain("--_line:var(--hub-focus-ring)");
    expect(
      rules(RELAY_CUT, ".hub-part-item[data-door]::after").join(" ").replace(/\s/gu, ""),
    ).toContain("clip-path:var(--hub-cut-ring)");
    expect(
      rules(RELAY_CUT, ".hub-part-item[data-door]:focus-visible::before").join(" "),
    ).toContain("opacity: 1");
  });

  it("frame each action with the shared diagonal edge inside a complete dock cell", () => {
    expect(rules(RELAY_CUT, RELAY_BUTTON).join(" ").replace(/\s/gu, "")).toContain(
      "--_line:var(--hub-line-default)",
    );
    expect(RELAY).not.toContain('[data-kind="actions"]');
    expect(rules(DOCK_ACTIONS, ".hub-part-actions > .hub-part-entry").join(" ")).toContain(
      "block-size: 124px",
    );
    expect(rules(DOCK_ACTIONS, ".hub-part-actions > .hub-part-entry").join(" ")).toContain(
      "block-size: 72px",
    );
  });

  it("fade the hover edge with opacity alone, and not at all under reduced motion", () => {
    const edge = rules(RELAY, `${RELAY_BUTTON}::before`).join(" ");
    expect(edge).toContain("transition: opacity var(--hub-motion-control) linear");
    const reduced = rules(RELAY, '[data-hub-motion="reduced"].hub-exp-relay [data-layout="relay"]');
    expect(reduced.join(" ")).toContain("transition: none");
  });
});

describe("Pixel City's crane and door", () => {
  it("whiten their sign on hover and set the sprite and the sign down on a press", () => {
    const hover = rules(PIXEL, `${PIXEL_ACTION}:hover .hub-part-label`);
    expect(hover).toEqual(["color: var(--pixel-sign-hover);"]);
    const down = ["transform: translate(-50%, var(--hub-px));"];
    expect(rules(PIXEL, `${PIXEL_ACTION}:active .hub-part-thumb-frame`)).toEqual(down);
    expect(rules(PIXEL, `${PIXEL_ACTION}:active .hub-part-label`)).toEqual(down);
  });
});

describe("a button's icon slot", () => {
  it("centres a glyph taller than the slot, so an unsized lucide icon stays on the label's middle", () => {
    const slots = rules(PRIMITIVES, ".hub-scope-button.hub-part-icon");
    expect(slots.find((body) => body.includes("inline-size"))).toContain("align-content: center");
  });
});

describe("the add tile (owner 2026-11-26)", () => {
  it("is one quiet + slot with Spaces, never a split pair", () => {
    expect(DOCK_ACTIONS).not.toContain("data-actions-open");
    expect(DOCK_ACTIONS).not.toContain("--hub-dock-add");
    expect(DOCK_ACTIONS).not.toContain("inset-block: 0 50%");
    expect(DOCK_ACTIONS).toContain('[data-has-spaces] [data-kind="create"]');
    // The add tile shows the glyph alone; Relay's word and Pixel's sign go with the split.
    expect(rules(DOCK_ACTIONS, '[data-has-spaces] [data-kind="create"] [data-part="label"]').join(" "))
      .toContain("display: none");
    expect(rules(DOCK_ACTIONS, '[data-has-spaces] [data-kind="create"] .hub-part-action-label').join(" "))
      .toContain("display: none");
  });

  it("draws the dialog's two cards side by side in each look's own material", () => {
    expect(rules(DOCK_ACTIONS, ".hub-dock-add-choices").join(" "))
      .toContain("grid-template-columns: repeat(2, minmax(0, 1fr))");
    expect(rules(DOCK_ACTIONS, ".hub-dock-add-choice").join(" "))
      .toContain("border: var(--hub-line-width) solid var(--hub-line-default)");
    expect(rules(DOCK_ACTIONS, ".hub-dock-add-choice:hover").join(" "))
      .toContain("border-color: var(--hub-accent)");
    expect(rules(DOCK_ACTIONS, ".hub-exp-relay .hub-dock-add-choice::before").join(" "))
      .toContain("clip-path: var(--hub-cut-ring)");
    expect(rules(DOCK_ACTIONS, ".hub-exp-pixel .hub-dock-add-choice").join(" "))
      .toContain("border-width: var(--hub-px)");
    expect(rules(DOCK_ACTIONS, ".hub-exp-terminal .hub-dock-add-choice-title").join(" "))
      .toContain("font: var(--hub-type-meta)");
  });
});
