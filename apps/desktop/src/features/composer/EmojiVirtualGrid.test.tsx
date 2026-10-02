import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { byRole, parseMarkup, type MarkupNode } from "../../test/markup";
import { EmojiVirtualGrid, emojiGridMove, type EmojiGridItem } from "./EmojiVirtualGrid";

const items: EmojiGridItem[] = Array.from({ length: 4000 }, (_, index) =>
  ({ key: `emoji-${index}`, char: "\u{1F600}", label: `Add emoji ${index}` }));
const render = (entries = items, initialKey?: string) => renderToStaticMarkup(
  <EmojiVirtualGrid items={entries} initialKey={initialKey} label="Emoji results"
    onPick={() => {}} onFocusSearch={() => {}} />);
function buttons(html: string): MarkupNode[] {
  const found: MarkupNode[] = [];
  const visit = (node: MarkupNode) => {
    if (node.tag === "button") found.push(node);
    node.children.forEach(visit);
  };
  visit(parseMarkup(html)); return found;
}

describe("the bounded emoji grid", () => {
  it("mounts only a small visible window for four thousand emoji", () => {
    const html = render();
    expect(buttons(html).length).toBeLessThanOrEqual(96);
    expect(buttons(html).length).toBeGreaterThan(8);
    expect(byRole(html, "grid", "Emoji results")?.attrs["aria-rowcount"]).toBe("500");
    expect(byRole(html, "button", "Add emoji 0")).not.toBeNull();
    expect(byRole(html, "button", "Add emoji 3999")).toBeNull();
  });

  it("has one roving Tab stop, even when the initial emoji is far off screen", () => {
    for (const key of [undefined, "emoji-3000"]) {
      const cells = buttons(render(items, key));
      expect(cells.filter((cell) => cell.attrs.tabindex === "0")).toHaveLength(1);
      expect(cells.length).toBeLessThanOrEqual(96);
    }
  });

  it("moves through an incomplete last row and sends Up from the first row back to search", () => {
    expect(emojiGridMove(7, 10, "ArrowDown")).toEqual({ kind: "cell", index: 9 });
    expect(emojiGridMove(9, 10, "ArrowDown")).toBeNull();
    expect(emojiGridMove(5, 10, "ArrowUp")).toEqual({ kind: "search" });
    expect(emojiGridMove(8, 10, "ArrowUp")).toEqual({ kind: "cell", index: 0 });
    expect(emojiGridMove(4, 4000, "End")).toEqual({ kind: "cell", index: 3999 });
    expect(emojiGridMove(3999, 4000, "Home")).toEqual({ kind: "cell", index: 0 });
    expect(emojiGridMove(0, 10, "ArrowLeft")).toBeNull();
  });

  it("keeps inert glyphs and accessible labels separate", () => {
    const html = render([{ key: "safe", char: "<img>", label: "Add safe emoji" }]);
    expect(byRole(html, "button", "Add safe emoji")).not.toBeNull();
    expect(html).not.toContain("<img>");
  });
});
