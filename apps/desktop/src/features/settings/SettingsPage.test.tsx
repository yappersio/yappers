import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { byRole, parseMarkup, textContent, type MarkupNode } from "../../test/markup";
import { SettingsPage, SettingsTabs } from "./SettingsPage";
import { ConnectionPrivacyCards } from "../connectionPrivacy/ConnectionPrivacyCards";
import { I18nProvider } from "../../i18n/I18nProvider";

function parts(node: MarkupNode, part: string): MarkupNode[] {
  const found = node.attrs["data-scope"] === "settings-page" && node.attrs["data-part"] === part ? [node] : [];
  return found.concat(node.children.flatMap((child) => parts(child, part)));
}

describe("SettingsPage optional header copy", () => {
  it("omits an absent description while retaining its labelled section, content and Save", () => {
    const html = renderToStaticMarkup(<SettingsPage titleId="language-title" title="Language" actions={<button type="button">Save</button>}><label>Language<select><option>English</option></select></label></SettingsPage>);
    const root = parseMarkup(html);
    expect(parts(root, "description")).toHaveLength(0);
    expect(parts(root, "root")[0].attrs["aria-labelledby"]).toBe("language-title");
    expect(byRole(html, "heading", "Language")).not.toBeNull();
    expect(byRole(html, "button", "Save")).not.toBeNull();
    expect(html).not.toContain("aria-describedby");
  });

  it("retains a supplied recovery/privacy boundary verbatim", () => {
    const html = renderToStaticMarkup(<SettingsPage titleId="privacy-title" title="Privacy" description="Recovery restores identity; it does not guarantee message history."><button type="button">Back up</button></SettingsPage>);
    expect(textContent(parts(parseMarkup(html), "description")[0])).toBe("Recovery restores identity; it does not guarantee message history.");
    expect(byRole(html, "button", "Back up")).not.toBeNull();
  });

  it("renders no tab bar when there is only one tab", () => {
    const html = renderToStaticMarkup(<SettingsTabs label="Network" tabs={[{ id: "one", label: "One", content: <p>Only</p> }]} />);
    expect(html).toContain("Only");
    expect(html).not.toContain('role="tablist"');
  });

  it("keeps a one-line IP exposure note on each compact connection card", () => {
    const html = renderToStaticMarkup(<I18nProvider initialPreference="en" systemLanguages={["en"]}><ConnectionPrivacyCards compact value="standard" onChange={() => undefined} /></I18nProvider>);
    expect(html).toContain("network address");
    expect(html).toContain("relay servers see your address");
  });
});
