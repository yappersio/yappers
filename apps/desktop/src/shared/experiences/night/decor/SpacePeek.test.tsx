import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { SwitcherSpaceItem } from "../../../../app/shell/switcherModel";
import { I18nProvider } from "../../../../i18n/I18nProvider";
import { defaultSpacePlace } from "../../../../state/appearance/spaceArtStore";
import { parseMarkup, textContent, type MarkupNode } from "../../../../test/markup";
import { SpacePeek } from "./SpacePeek";

function parts(node: MarkupNode, name: string): MarkupNode[] {
  const found = node.attrs["data-scope"] === "night-peek" && node.attrs["data-part"] === name ? [node] : [];
  return found.concat(node.children.flatMap((child) => parts(child, name)));
}
const item: SwitcherSpaceItem = {
  kind: "space", id: "space:tokyo", ref: { kind: "space", spaceId: "tokyo" }, pinned: false,
  folderId: null, docked: false, spaceId: "tokyo", name: "Tokyo Crew", place: defaultSpacePlace("tokyo"),
  code: "TCR", avatar: null, channelCount: 4, unread: 3, attention: null, voiceLive: true,
  refreshing: false, owner: false, syncing: null, canManage: false, canMirror: false,
};

describe("Night peek copy", () => {
  it.each(["en", "tr"] as const)("keeps %s Space facts and decorative preview without a pointer-only travel caption", (locale) => {
    const html = renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}><SpacePeek item={item} anchor={null} /></I18nProvider>);
    const root = parseMarkup(html);
    expect(parts(root, "hint")).toHaveLength(0);
    expect(parts(root, "view")[0].attrs["aria-hidden"]).toBe("true");
    expect(textContent(parts(root, "name")[0])).toBe("Tokyo Crew");
    expect(textContent(parts(root, "facts")[0])).toContain(locale === "en" ? "4 channels" : "4 kanal");
    expect(textContent(parts(root, "facts")[0])).toContain(locale === "en" ? "3 unread" : "3 okunmamış");
    expect(html).not.toContain(locale === "en" ? "Click to travel" : "Gitmek için tıkla");
  });
});
