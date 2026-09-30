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
const PIXEL = stylesheet("skins/shell-pixel.css");
const PRIMITIVES = stylesheet("components/primitives.css");

/** The declarations of every rule whose selector holds `selector`, comments left out. */
function rules(css: string, selector: string): string[] {
  const bare = css.replace(/\/\*[\s\S]*?\*\//gu, "");
  return [...bare.matchAll(/([^{}]+)\{([^{}]*)\}/gu)]
    .filter((rule) => rule[1].includes(selector))
    .map((rule) => rule[2].replace(/\s+/gu, " ").trim());
}

const RELAY_BUTTON = '[data-part="item"][data-door="action"]';
const RELAY_ENTRY = '[data-part="entry"]';
const PIXEL_ACTION = ':is([data-kind="create"], [data-kind="join"])';

describe("Relay's create and join buttons", () => {
  it("have a hover, a pressed and a focus state each, of their own", () => {
    expect(rules(RELAY, `${RELAY_BUTTON}:hover`).join(" ")).toContain("color: var(--hub-accent)");
    expect(rules(RELAY, `${RELAY_BUTTON}:active`).join(" ")).toContain("background: var(--hub-accent)");
    expect(rules(RELAY, `${RELAY_BUTTON}:focus-visible`).join(" ")).toContain("border-color: transparent");
    // The doors' focus ring is drawn on the button's ::after, so the ring is the same as theirs.
    expect(rules(RELAY, '[data-part="item"][data-door]:focus-visible::after')).not.toHaveLength(0);
  });

  it("draw the dashed edge on each button, not on a tile around both", () => {
    expect(rules(RELAY, RELAY_BUTTON).join(" ")).toContain("border: 1px dashed var(--hub-line-default)");
    expect(RELAY).not.toContain('[data-kind="actions"]');
    // One box each: the two entries are 30 px tall, the second 6 px below the first.
    expect(rules(RELAY, `${RELAY_ENTRY}:is([data-kind="create"], [data-kind="join"])`)).toEqual([
      "height: 30px;",
    ]);
    expect(rules(RELAY, `${RELAY_ENTRY}[data-kind="join"]`)).toEqual(["margin-block-start: 6px;"]);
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
    const hover = rules(PIXEL, `${PIXEL_ACTION}:hover [data-part="label"]`);
    expect(hover).toEqual(["color: var(--pixel-sign-hover);"]);
    const down = ["transform: translate(-50%, var(--hub-px));"];
    expect(rules(PIXEL, `${PIXEL_ACTION}:active [data-part="thumb-frame"]`)).toEqual(down);
    expect(rules(PIXEL, `${PIXEL_ACTION}:active [data-part="label"]`)).toEqual(down);
  });
});

describe("a button's icon slot", () => {
  it("centres a glyph taller than the slot, so an unsized lucide icon stays on the label's middle", () => {
    const slots = rules(PRIMITIVES, '[data-scope="button"][data-part="icon"]');
    expect(slots.find((body) => body.includes("inline-size"))).toContain("align-content: center");
  });
});
