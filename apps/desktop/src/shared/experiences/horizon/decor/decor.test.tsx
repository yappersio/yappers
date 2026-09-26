// Markup tests of Horizon's decor (design-system 6.6): rendered with
// renderToStaticMarkup in en and tr, asserted by role, accessible name and
// anatomy hooks.

import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { SwitcherItem, SwitcherSpaceItem } from "../../../../app/shell/switcherModel";
import type { SwitcherItemBindings, SwitcherProps } from "../../../../app/shell/useSwitcherItem";
import { I18nProvider } from "../../../../i18n/I18nProvider";
import { defaultSpacePlace } from "../../../../state/appearance/spaceArtStore";
import { hasPart, parseMarkup, textContent, type MarkupNode } from "../../../../test/markup";
import { DeliveryTickArt } from "./DeliveryTickArt";
import { SpaceHeader } from "./SpaceHeader";
import { SpaceSwitcher, arcOverflow } from "./SpaceSwitcher";
import { Wordmark } from "./Wordmark";

type Locale = "en" | "tr";

function render(element: ReactElement, locale: Locale = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      {element}
    </I18nProvider>,
  );
}

function findAll(root: MarkupNode, attrs: Record<string, string>): MarkupNode[] {
  const found: MarkupNode[] = [];
  const visit = (node: MarkupNode) => {
    if (Object.entries(attrs).every(([name, value]) => node.attrs[name] === value)) found.push(node);
    node.children.forEach(visit);
  };
  visit(root);
  return found;
}

function space(
  spaceId: string,
  name: string,
  extra: Partial<SwitcherSpaceItem> = {},
): SwitcherSpaceItem {
  return {
    kind: "space",
    id: `space:${spaceId}`,
    ref: { kind: "space", spaceId },
    pinned: false,
    folderId: null,
    docked: false,
    spaceId,
    name,
    place: defaultSpacePlace(spaceId),
    code: name.slice(0, 3).toUpperCase(),
    avatar: null,
    channelCount: 4,
    unread: null,
    attention: null,
    voiceLive: null,
    refreshing: false,
    owner: false,
    syncing: null,
    canManage: false,
    ...extra,
  };
}

function switcherProps(
  items: SwitcherItem[],
  currentId: string | null,
  hidden: ReadonlySet<number> = new Set(),
): SwitcherProps {
  const noop = () => undefined;
  return {
    items,
    currentId,
    orientation: "horizontal",
    label: "Spaces",
    status: "ready",
    onRetry: noop,
    onActivate: noop,
    onPrepare: noop,
    onContextMenu: noop,
    accountId: "account-a",
    hidden,
    onOverflow: noop,
    moreProps: () => ({
      ref: noop,
      tabIndex: -1,
      "aria-label": `More, ${hidden.size} hidden`,
      "aria-haspopup": "menu",
      "aria-expanded": false,
      "data-switcher-more": "",
      onClick: noop,
      onKeyDown: noop,
      onFocus: noop,
    }),
    itemProps: (index): SwitcherItemBindings => {
      const item = items[index];
      return {
        ref: noop,
        tabIndex: item.id === currentId ? 0 : -1,
        "aria-label": item.kind === "space" ? item.name : item.id,
        "aria-current": item.id === currentId ? "page" : undefined,
        "data-switcher-item": item.id,
        "data-kind": item.kind,
        onClick: noop,
        onKeyDown: noop,
        onFocus: noop,
        onContextMenu: noop,
        onPointerEnter: noop,
        onPointerLeave: noop,
        onPointerDown: noop,
        onPointerMove: noop,
        onPointerUp: noop,
        onPointerCancel: noop,
        onLostPointerCapture: noop,
      };
    },
  };
}

/** The arc's entries. */
function arcEntries(root: MarkupNode): MarkupNode[] {
  return findAll(root, { "data-scope": "switcher", "data-part": "entry", "data-arc": "" });
}

/** A beacon's parts named `part`. */
function beaconParts(entry: MarkupNode, part: string): MarkupNode[] {
  return findAll(entry, { "data-scope": "horizon-beacon", "data-part": part });
}

/** A custom property of an element's inline style. */
function styleVar(node: MarkupNode, name: string): string | undefined {
  const match = new RegExp(`${name}:\\s*([^;]+)`).exec(node.attrs.style ?? "");
  return match?.[1]?.trim();
}

describe("Horizon arc", () => {
  const items: SwitcherItem[] = [
    space("tokyo", "Tokyo Crew", { unread: 4 }),
    space("istanbul", "Istanbul", { unread: 120, voiceLive: true }),
    space("fjord", "Fjord Walkers"),
    { kind: "create", id: "create" },
  ];

  it("stands every Space on the arc as a beacon, the current one in focus", () => {
    const root = parseMarkup(render(<SpaceSwitcher {...switcherProps(items, "space:istanbul")} />));
    const entries = arcEntries(root);
    expect(entries).toHaveLength(3);
    expect(entries.map((entry) => styleVar(entry, "--act"))).toEqual(["0", "1", "0"]);
    const labels = entries.map((entry) => beaconParts(entry, "label")[0]);
    expect(labels.map(textContent)).toEqual(["Tokyo Crew", "Istanbul", "Fjord Walkers"]);
    for (const label of labels) expect(label.attrs["aria-hidden"]).toBe("true");
  });

  it("counts unread on the badge (99+ past 99) and marks live voice", () => {
    const root = parseMarkup(render(<SpaceSwitcher {...switcherProps(items, "space:tokyo")} />));
    const entries = arcEntries(root);
    const badges = entries.map((entry) => beaconParts(entry, "badge").map(textContent));
    expect(badges).toEqual([["4"], ["99+"], []]);
    expect(beaconParts(entries[1], "voice")).toHaveLength(1);
  });

  it("keeps hidden beacons inert and reports only beacons beyond reach, never the current one", () => {
    const props = switcherProps(items, "space:tokyo", new Set([2]));
    const root = parseMarkup(render(<SpaceSwitcher {...props} />));
    const hidden = findAll(root, {
      "data-scope": "switcher",
      "data-part": "entry",
      "data-overflow": "",
    });
    expect(hidden.map((entry) => entry.attrs["data-index"])).toEqual(["2"]);
    expect(hidden[0].attrs.inert).toBeDefined();
    const arc = [0, 1, 2, 3, 4, 5, 6];
    expect(arcOverflow(arc, 0, 0)).toEqual([3, 4, 5, 6]);
    expect(arcOverflow(arc, 3, 6)).toEqual([0]);
    expect(arcOverflow(arc, 6, 0)).toEqual([1, 2, 3]);
  });
});

describe("Horizon Space header", () => {
  const props = {
    space: { id: "7f3a9c21deadbeef", name: "Istanbul", code: "IST" },
    place: defaultSpacePlace("s"),
  };

  it("shows the place line, the counts the app knows and the Space's encryption", () => {
    const facts = { syncing: null, members: 12, online: 3, peers: null };
    const markup = render(<SpaceHeader {...props} status="ready" facts={facts} />);
    const root = parseMarkup(markup);
    expect(textContent(findAll(root, { "data-part": "place" })[0])).toBe("IST \u00b7 7F3A9C21");
    expect(textContent(findAll(root, { "data-part": "online" })[0])).toBe("3 online");
    expect(textContent(findAll(root, { "data-part": "members" })[0])).toBe("12 members");
    const e2ee = findAll(root, { "data-part": "e2ee" })[0];
    expect(textContent(e2ee)).toContain("E2EE");
    expect(textContent(e2ee)).toContain("End-to-end encrypted");
  });

  it("claims no counts it does not know", () => {
    const root = parseMarkup(render(<SpaceHeader {...props} status="ready" />));
    expect(findAll(root, { "data-part": "online" })).toHaveLength(0);
    expect(findAll(root, { "data-part": "members" })).toHaveLength(0);
  });

  it("says a refresh failed and offers Retry, in Turkish too", () => {
    const markup = render(<SpaceHeader {...props} status="error" onRetry={() => undefined} />, "tr");
    const root = parseMarkup(markup);
    expect(findAll(root, { "data-part": "state" })[0].attrs.role).toBe("status");
    expect(markup).toContain("Yeniden dene");
    expect(markup).toContain("U\u00e7tan uca \u015fifreli");
  });
});

describe("Horizon small decor", () => {
  it("names the product in the wordmark and keeps the mark decorative", () => {
    const root = parseMarkup(render(<Wordmark size="md" />));
    expect(textContent(root)).toBe("Hub");
    expect(findAll(root, { "data-part": "mark" })[0].attrs["aria-hidden"]).toBe("true");
  });

  it("draws the check alone when sent and both strokes, each its own layer, when delivered", () => {
    const sent = render(<DeliveryTickArt state="sent" />);
    const delivered = render(<DeliveryTickArt state="delivered" />);
    expect(hasPart(sent, "delivery-tick", "first")).toBe(true);
    expect(hasPart(sent, "delivery-tick", "second")).toBe(false);
    expect(hasPart(delivered, "delivery-tick", "second")).toBe(true);
    expect(delivered).toMatch(/<svg data-scope="delivery-tick" data-part="second"/);
  });
});
