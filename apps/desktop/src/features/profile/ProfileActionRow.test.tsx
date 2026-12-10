import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { byRole, parseMarkup, type MarkupNode } from "../../test/markup";

import { ProfileActionGroup, ProfileActionRow } from "./ProfileActionRow";

function all(html: string, match: (node: MarkupNode) => boolean): MarkupNode[] {
  const found: MarkupNode[] = [];
  const visit = (node: MarkupNode) => {
    if (node.tag !== "#text" && match(node)) found.push(node);
    node.children.forEach(visit);
  };
  visit(parseMarkup(html));
  return found;
}

describe("the profile action row", () => {
  const html = renderToStaticMarkup(
    <ProfileActionGroup label="History">
      <ProfileActionRow icon={<i data-test="icon" />} chevron state="Asked" tip={<b data-test="tip" />} onClick={vi.fn()}>
        Request history from a friend whose name is rather long
      </ProfileActionRow>
      <ProfileActionRow icon={<i />} tone="danger" onClick={vi.fn()}>Remove friend</ProfileActionRow>
    </ProfileActionGroup>,
  );

  it("is one real button per action, with the icon, label and state inside and the (?) beside it", () => {
    const presses = all(html, (node) => node.attrs["data-part"] === "press");
    expect(presses).toHaveLength(2);
    expect(presses.every((node) => node.tag === "button")).toBe(true);
    const [first] = presses;
    expect(all(html, (node) => node.attrs["data-test"] === "icon")[0]?.parent?.attrs["data-part"]).toBe("icon");
    expect(all(html, (node) => node.attrs["data-part"] === "state")).toHaveLength(1);
    expect(all(html, (node) => node.attrs["data-part"] === "chevron")).toHaveLength(1);
    // The tip is a sibling of the press button, never nested inside it (no button in a button).
    const tip = all(html, (node) => node.attrs["data-test"] === "tip")[0]!;
    for (let node = tip.parent; node !== null; node = node.parent) expect(node).not.toBe(first);
    expect(byRole(html, "button", "Remove friend")).not.toBeNull();
  });

  it("takes the danger tone only where asked, and groups rows under a small label", () => {
    const rows = all(html, (node) => node.attrs["data-part"] === "row");
    expect(rows.map((node) => node.attrs["data-tone"])).toEqual([undefined, "danger"]);
    expect(all(html, (node) => node.attrs["data-part"] === "group-label")[0]?.children[0]?.text).toBe("History");
  });
});
