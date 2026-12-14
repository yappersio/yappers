import { describe, expect, it, vi } from "vitest";

const { readFileSync } = await vi.importActual<{ readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
const sheets = ["../../styles/features/spaces-channel.css", "../../styles/skins/spaces.css", "../../styles/skins/shell-terminal.css",
  "../../styles/tokens/recipes/skins-spaces.css"].map(path => [path, readFileSync(new URL(path, import.meta.url), "utf8")] as const);

/** The bodies of every rule whose selector list names the open channel row's link. */
function activeRowRules(css: string): string[] {
  const bodies: string[] = [];
  const pattern = /([^{}]+)\{([^{}]*)\}/gu;
  for (const match of css.matchAll(pattern)) {
    // The link itself, not a part inside it or a pseudo-element drawn over it.
    if (match[1].split(",").some(part => part.trim().endsWith('.hub-scope-channel-row.hub-part-link[aria-current="page"]'))) bodies.push(match[2]);
  }
  return bodies;
}

// Pixel's open row took `margin: 2px 2px 4px` against its neighbours' 0, so it stood 6 px taller
// and every row under it moved when the selection moved (in the Space sidebar and the Canvas
// Space window's tree alike). The open row is drawn with colour and shadows only, in every look.
describe("the open channel row's box", () => {
  it("is the same as every other row's in every look", () => {
    for (const [path, css] of sheets) {
      for (const body of activeRowRules(css)) {
        const declarations = body.split(";").map(line => line.trim()).filter(Boolean);
        for (const declaration of declarations) {
          const [property, value = ""] = declaration.split(":").map(part => part.trim());
          if (/^(padding(-block|-top|-bottom|-block-start|-block-end)?|border|border-width|border-(top|bottom|block|block-start|block-end)(-width)?|block-size|height|min-height|min-block-size)$/u.test(property)) throw new Error(`${path}: ${declaration}`);
          if (property === "margin" || property === "margin-block") expect(value.split(/\s+/u)[0], `${path}: ${declaration}`).toMatch(/^0(px)?$/u);
          if (property === "margin" && value.split(/\s+/u).length >= 3) expect(value.split(/\s+/u)[2], `${path}: ${declaration}`).toMatch(/^0(px)?$/u);
          if (/^margin-(top|bottom|block-start|block-end)$/u.test(property)) expect(value, `${path}: ${declaration}`).toMatch(/^0(px)?$/u);
        }
      }
    }
  });

  it("centres Pixel's gear on the row's height", () => {
    const pixel = sheets[1][1];
    const tool = pixel.match(/\.hub-scope-channel-row\.hub-part-tool \{([^}]*)\}/gu)?.find(body => body.includes("position: absolute")) ?? "";
    expect(tool).toMatch(/inset-block:\s*0;/u);
    expect(tool).toMatch(/align-items:\s*center;/u);
  });
});
