import { describe, expect, it } from "vitest";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

// The invite dialog's stylesheets (test round 1, wave 3, T41): the morph moves with transform and
// opacity only, in every look, and nothing loops in a dialog that is closing.

const FEATURES = readFileSync(new URL("../../styles/features/invite-flow.css", import.meta.url), "utf8");
const SKINS = readFileSync(new URL("../../styles/skins/invite-flow.css", import.meta.url), "utf8");
const MANIFEST = readFileSync(new URL("../../styles/imports/invite-flow.css", import.meta.url), "utf8");
const INDEX = readFileSync(new URL("../../styles/index.css", import.meta.url), "utf8") +
  readFileSync(new URL("../../styles/completion.css", import.meta.url), "utf8");

const LOOKS = ["sky", "night", "lens", "horizon", "pixel", "relay"] as const;

/** Every `@keyframes` block: its name and the properties its frames set. */
function keyframes(css: string): { name: string; properties: string[] }[] {
  const blocks = [...css.matchAll(/@keyframes\s+([\w-]+)\s*\{([\s\S]*?)\n\}/gu)];
  return blocks.map((block) => {
    const frames = block[2];
    const declarations = [...frames.matchAll(/\{([^}]*)\}/gu)].map((frame) => frame[1]);
    const properties = declarations.flatMap((body) =>
      body
        .split(";")
        .map((declaration) => declaration.split(":")[0]?.trim() ?? "")
        .filter((name) => name.length > 0),
    );
    return { name: block[1], properties };
  });
}

/** The property names each `transition:` declaration of `css` lists. */
function transitionProperties(css: string): string[] {
  const found: string[] = [];
  for (const declaration of css.matchAll(/transition:([^;]+);/gu)) {
    for (const part of declaration[1].split(",")) {
      const name = part.trim().split(/\s+/u)[0];
      if (name.length > 0) found.push(name);
    }
  }
  return found;
}

describe("the manifest", () => {
  it("puts the structure in the features layer and the looks in the skins layer", () => {
    expect(MANIFEST).toContain('@import url("../features/invite-flow.css") layer(hub.features);');
    expect(MANIFEST).toContain('@import url("../skins/invite-flow.css") layer(hub.skins);');
  });

  it("is imported by the entry stylesheet", () => {
    expect(INDEX).toContain('@import url("./imports/invite-flow.css");');
  });
});

describe("the morph animates transform and opacity only", () => {
  it("moves the views, titles and rows with transform and opacity, visibility flipping after", () => {
    const allowed = new Set(["opacity", "transform", "visibility", "border-color", "background-color"]);
    const names = transitionProperties(FEATURES);
    expect(names.length).toBeGreaterThan(0);
    for (const name of names) expect(allowed.has(name)).toBe(true);
    // The two panes and the titles carry no colour or size transition at all.
    const paneRule = /\.hub-part-pane \{[^}]*\}/u.exec(FEATURES)?.[0] ?? "";
    expect(paneRule).toContain("transition:");
    expect(paneRule).not.toMatch(/(?:width|height|margin|padding|top|left|inset)\s+var/u);
  });

  it("sets nothing but transform and opacity in any keyframes", () => {
    const all = [...keyframes(FEATURES), ...keyframes(SKINS)];
    expect(all.length).toBeGreaterThanOrEqual(1 + LOOKS.length * 2);
    for (const frames of all) {
      for (const property of frames.properties) {
        expect(["transform", "opacity"], `${frames.name} sets ${property}`).toContain(property);
      }
    }
  });
});

describe("every look moves the dialog its own way", () => {
  for (const look of LOOKS) {
    it(`${look} sets the morph, the pulse and the motif`, () => {
      const start = SKINS.indexOf(`.hub-exp-${look} {`);
      expect(start).toBeGreaterThan(-1);
      const next = SKINS.indexOf("\n.hub-exp-", start + 1);
      const reduced = SKINS.indexOf(":root[data-hub-motion=\"reduced\"]", start);
      const end = Math.min(...[next, reduced].filter((index) => index > start));
      const block = SKINS.slice(start, end);
      for (const variable of ["--_leave", "--_arrive", "--_row-from", "--_motif:"]) {
        expect(block, `${look} lacks ${variable}`).toContain(variable);
      }
      expect(block).toContain(`invite-${look}-pulse`);
      expect(SKINS).toContain(`@keyframes invite-${look}-pulse`);
      expect(block).toContain('.hub-part-motif > i');
    });
  }

  it("drops the travel, the pulse and the motif under reduced motion, keeping the fade", () => {
    const reduced = SKINS.slice(SKINS.indexOf(":root[data-hub-motion=\"reduced\"]"));
    const dropped = ["--_leave: none", "--_arrive: none", "--_row-from: none", "--_motif: none"];
    for (const declaration of [...dropped, "animation: none"]) {
      expect(reduced).toContain(declaration);
    }
    expect(reduced).not.toContain("opacity: 0");
  });
});

describe("nothing loops in a dialog that is closing", () => {
  it("applies the motif's animation only while the dialog is not closing", () => {
    const frame = /\.hub-scope-dialog\.hub-part-content\[data-invite-flow\]/u.source;
    const rule = new RegExp(`${frame}:not\\(\\[data-status="close"\\]\\)[\\s\\S]*?\\{[^}]*animation:\\s*var\\(--_motif`, "u");
    expect(FEATURES).toMatch(rule);
  });

  it("puts a loop only into a look's custom property, never straight onto a part", () => {
    expect(FEATURES).not.toContain("infinite");
    for (const line of SKINS.split("\n")) {
      if (line.includes("infinite")) expect(line.trim().startsWith("--_motif:")).toBe(true);
    }
  });

  it("stops the skeleton and the spinner too once the dialog closes", () => {
    const looping = String.raw`\.hub-scope-skeleton\.hub-part-item, \.hub-scope-spinner\.hub-part-arc`;
    const rule = new RegExp(`\\[data-status="close"\\]\\s*:is\\(${looping}\\)\\s*\\{\\s*animation:\\s*none`, "u");
    expect(FEATURES).toMatch(rule);
  });
});
