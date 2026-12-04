import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { byRole, parseMarkup, type MarkupNode } from "../../../../test/markup";
import { GameIcon } from "./GameIcon";
import { GAME_ICONS } from "./icons";
import { loadGameIcons } from "./registry";

/** The one `<svg>` a render produces. */
function svgOf(html: string): MarkupNode {
  const svg = parseMarkup(html).children[0];
  expect(svg.tag).toBe("svg");
  return svg;
}

/** Every element name in a subtree, the node's own first. */
function tagNames(node: MarkupNode): string[] {
  return [node.tag, ...node.children.flatMap(tagNames)];
}

describe("GameIcon before the registry has loaded", () => {
  it("keeps an empty box of the requested size", () => {
    const svg = svgOf(renderToStaticMarkup(<GameIcon id="crown" size={32} />));
    expect(svg.attrs["data-state"]).toBe("empty");
    expect(svg.attrs.width).toBe("32");
    expect(svg.attrs.height).toBe("32");
    expect(svg.children).toHaveLength(0);
  });
});

describe("GameIcon", () => {
  it("draws the artist's paths, unchanged, filled with the current colour", async () => {
    await loadGameIcons();
    const svg = svgOf(renderToStaticMarkup(<GameIcon id="crown" />));
    expect(svg.attrs["data-scope"]).toBe("game-icon");
    expect(svg.attrs["data-part"]).toBe("root");
    expect(svg.attrs["data-icon"]).toBe("crown");
    expect(svg.attrs["data-state"]).toBe("ready");
    expect(svg.attrs.viewBox).toBe("0 0 512 512");
    expect(svg.attrs.fill).toBe("currentColor");
    expect(svg.children.map((path) => path.attrs.d)).toEqual(GAME_ICONS.crown.paths);
  });

  it("draws a framed icon in its own box, so its drawing sits centred like the rest", () => {
    const svg = svgOf(renderToStaticMarkup(<GameIcon id="chess-pawn" />));
    expect(GAME_ICONS["chess-pawn"].viewBox).toBe("71 123 370 370");
    expect(svg.attrs.viewBox).toBe("71 123 370 370");
  });

  it("is 20 px unless told otherwise, and takes a class", () => {
    const svg = svgOf(renderToStaticMarkup(<GameIcon id="crown" className="badge-icon" />));
    expect(svg.attrs.width).toBe("20");
    expect(svg.attrs.height).toBe("20");
    expect(svg.attrs.class.split(/\s+/)).toEqual([
      "badge-icon", "hub-has-scope", "hub-scope-game-icon", "hub-has-part", "hub-part-root",
    ]);
    expect(svg.attrs["data-scope"]).toBe("game-icon");
    expect(svg.attrs["data-part"]).toBe("root");
  });

  it("is decorative without a title", () => {
    const svg = svgOf(renderToStaticMarkup(<GameIcon id="crown" />));
    expect(svg.attrs["aria-hidden"]).toBe("true");
    expect(svg.attrs.role).toBeUndefined();
    expect(svg.attrs["aria-label"]).toBeUndefined();
    expect(svg.attrs.focusable).toBe("false");
  });

  it("is an image named by its title, with no native tooltip", () => {
    const html = renderToStaticMarkup(<GameIcon id="crown" title="Owner" />);
    expect(byRole(html, "img", "Owner")).not.toBeNull();
    expect(svgOf(html).attrs["aria-hidden"]).toBeUndefined();
    expect(tagNames(svgOf(html))).not.toContain("title");
  });

  it("treats an empty title as no title", () => {
    const svg = svgOf(renderToStaticMarkup(<GameIcon id="crown" title="" />));
    expect(svg.attrs["aria-hidden"]).toBe("true");
  });

  it("draws an empty box for an id that is not in the library, prototype names included", () => {
    for (const id of ["no-such-icon", "__proto__", "constructor", "toString", ""]) {
      const svg = svgOf(renderToStaticMarkup(<GameIcon id={id} size={24} />));
      expect(svg.attrs["data-state"], id).toBe("empty");
      expect(svg.attrs.width, id).toBe("24");
      expect(svg.children, id).toHaveLength(0);
    }
  });
});
