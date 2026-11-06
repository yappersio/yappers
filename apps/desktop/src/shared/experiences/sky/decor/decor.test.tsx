// Markup tests of Open Sky's decor (design-system 6.6): rendered with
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

const TOKYO = { id: "space-tokyo", name: "Tokyo Crew", code: "TCR" };
const TOKYO_PLACE = defaultSpacePlace(TOKYO.id);

describe("Open Sky's Space header", () => {
  it("states only the facts the app reports", () => {
    const bare = parseMarkup(html(<SpaceHeader space={TOKYO} place={TOKYO_PLACE} status="ready" />));
    expect(findAll(bare, { "data-scope": "space-header", "data-part": "online" })).toHaveLength(0);
    expect(findAll(bare, { "data-scope": "space-header", "data-part": "members" })).toHaveLength(0);
    const facts = { syncing: null, members: 24, online: 8, peers: null };
    const full = parseMarkup(html(<SpaceHeader space={TOKYO} place={TOKYO_PLACE} status="ready" facts={facts} />));
    expect(textContent(findAll(full, { "data-scope": "space-header", "data-part": "online" })[0])).toBe("8 online");
    expect(textContent(findAll(full, { "data-scope": "space-header", "data-part": "members" })[0])).toBe(
      "24 members",
    );
  });

  it("says the syncing state when the Space is not here yet, in Turkish too", () => {
    const facts = { syncing: "noPeerReachable" as const, members: null, online: null, peers: null };
    const en = html(<SpaceHeader space={TOKYO} place={TOKYO_PLACE} status="ready" facts={facts} />);
    expect(en).toContain("Waiting for an online member");
    const tr = html(<SpaceHeader space={TOKYO} place={TOKYO_PLACE} status="ready" facts={facts} />, "tr");
    expect(tr).toContain("\u00c7evrimi\u00e7i \u00fcye bekleniyor");
  });

  it("offers Retry only after a failed load, in Turkish too", () => {
    const ready = html(<SpaceHeader space={TOKYO} place={TOKYO_PLACE} status="ready" onRetry={() => undefined} />);
    expect(byRole(ready, "button", "Retry")).toBeNull();
    expect(textContent(byRole(ready, "status") as MarkupNode)).toBe("");
    expect(findAll(parseMarkup(ready), { "data-part": "e2ee" })).toHaveLength(0);
    const failed = html(<SpaceHeader space={TOKYO} place={TOKYO_PLACE} status="error" onRetry={() => undefined} />, "tr");
    expect(byRole(failed, "button", "Tekrar dene")).not.toBeNull();
  });

  it("makes the name the Space menu, its chevron beside it, only when the screen gives one", () => {
    expect(countRole(html(<SpaceHeader space={TOKYO} place={TOKYO_PLACE} status="ready" />), "button")).toBe(0);
    const menu = { label: "Tokyo Crew menu", items: [{ id: "invite", label: "Invite", onSelect: () => undefined }] };
    const withMenu = html(<SpaceHeader space={TOKYO} place={TOKYO_PLACE} status="ready" menu={menu} />);
    expect(byRole(withMenu, "button", "Tokyo Crew menu")).not.toBeNull();
  });
});
