import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { byRole, parseMarkup, textContent, type MarkupNode } from "../../test/markup";
import { SettingsPage } from "./SettingsPage";

function parts(node: MarkupNode, part: string): MarkupNode[] {
  const found = node.attrs["data-scope"] === "settings-page" && node.attrs["data-part"] === part ? [node] : [];
  return found.concat(node.children.flatMap((child) => parts(child, part)));
}

describe("SettingsPage optional header copy", () => {
  it("omits an absent description while retaining its labelled section, scope, content and Save", () => {
    const html = renderToStaticMarkup(<SettingsPage titleId="language-title" title="Language" scope="This device" actions={<button type="button">Save</button>}><label>Language<select><option>English</option></select></label></SettingsPage>);
    const root = parseMarkup(html);
    expect(parts(root, "description")).toHaveLength(0);
    expect(parts(root, "root")[0].attrs["aria-labelledby"]).toBe("language-title");
    expect(textContent(parts(root, "scope")[0])).toBe("This device");
    expect(byRole(html, "heading", "Language")).not.toBeNull();
    expect(byRole(html, "button", "Save")).not.toBeNull();
    expect(html).not.toContain("aria-describedby");
  });

  it("retains a supplied recovery/privacy boundary verbatim", () => {
    const html = renderToStaticMarkup(<SettingsPage titleId="privacy-title" title="Privacy" description="Recovery restores identity; it does not guarantee message history."><button type="button">Back up</button></SettingsPage>);
    expect(textContent(parts(parseMarkup(html), "description")[0])).toBe("Recovery restores identity; it does not guarantee message history.");
    expect(byRole(html, "button", "Back up")).not.toBeNull();
  });
});
