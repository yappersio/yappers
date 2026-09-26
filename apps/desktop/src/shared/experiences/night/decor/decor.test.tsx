// Markup tests of Night Transit's decor (design-system 6.6): rendered with
// renderToStaticMarkup in en and tr, asserted by role, accessible name and
// anatomy hooks.

import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../../../i18n/I18nProvider";
import { defaultSpacePlace } from "../../../../state/appearance/spaceArtStore";
import { byRole, countRole, parseMarkup, textContent, type MarkupNode } from "../../../../test/markup";
import { SpaceHeader } from "./SpaceHeader";

type Locale = "en" | "tr";

function html(element: ReactElement, locale: Locale = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      {element}
    </I18nProvider>,
  );
}

/** Every node of the tree whose attributes include all of `attrs`. */
function findAll(root: MarkupNode, attrs: Record<string, string>): MarkupNode[] {
  const found: MarkupNode[] = [];
  const visit = (node: MarkupNode) => {
    if (Object.entries(attrs).every(([name, value]) => node.attrs[name] === value)) found.push(node);
    node.children.forEach(visit);
  };
  visit(root);
  return found;
}

const props = { space: { id: "tokyo", name: "Tokyo Crew", code: "TCR" }, place: defaultSpacePlace("tokyo") };

describe("Night Transit's station sign", () => {
  it("states only the facts the app reports", () => {
    const bare = parseMarkup(html(<SpaceHeader {...props} status="ready" />));
    expect(findAll(bare, { "data-scope": "space-header", "data-part": "online" })).toHaveLength(0);
    expect(findAll(bare, { "data-scope": "space-header", "data-part": "members" })).toHaveLength(0);
    const facts = { syncing: null, members: 14, online: 6, peers: null };
    const full = parseMarkup(html(<SpaceHeader {...props} status="ready" facts={facts} />));
    expect(textContent(findAll(full, { "data-scope": "space-header", "data-part": "online" })[0])).toBe("6 online");
    expect(textContent(findAll(full, { "data-scope": "space-header", "data-part": "members" })[0])).toBe(
      "14 members",
    );
  });

  it("says the syncing state when the Space is not here yet, in Turkish too", () => {
    const facts = { syncing: "connecting" as const, members: null, online: null, peers: null };
    const en = html(<SpaceHeader {...props} status="ready" facts={facts} />);
    expect(en).toContain("Syncing");
    const tr = html(<SpaceHeader {...props} status="ready" facts={facts} />, "tr");
    expect(tr).toContain("E\u015fitleniyor");
  });

  it("offers Retry only after a failed load", () => {
    expect(byRole(html(<SpaceHeader {...props} status="error" />), "button", "Retry")).toBeNull();
    const failed = html(<SpaceHeader {...props} status="error" onRetry={() => undefined} />);
    expect(byRole(failed, "button", "Retry")).not.toBeNull();
  });

  it("opens the Space menu from the glass chevron only when the screen gives one", () => {
    expect(countRole(html(<SpaceHeader {...props} status="ready" />), "button")).toBe(0);
    const menu = { label: "Tokyo Crew menu", items: [{ id: "invite", label: "Invite", onSelect: () => undefined }] };
    const withMenu = html(<SpaceHeader {...props} status="ready" menu={menu} />);
    expect(byRole(withMenu, "button", "Tokyo Crew menu")).not.toBeNull();
  });
});
