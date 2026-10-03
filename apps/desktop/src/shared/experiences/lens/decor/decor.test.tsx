// Markup tests of Aperture's decor (design-system 6.6): rendered with
// renderToStaticMarkup in en and tr, asserted by role, accessible name and
// anatomy hooks.

import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { SwitcherItem, SwitcherSpaceItem } from "../../../../app/shell/switcherModel";
import type { SwitcherItemBindings, SwitcherProps } from "../../../../app/shell/useSwitcherItem";
import { I18nProvider } from "../../../../i18n/I18nProvider";
import { defaultSpacePlace } from "../../../../state/appearance/spaceArtStore";
import { Wordmark as DefaultWordmark } from "../../../theme/decor-defaults/Wordmark";
import { hasPart, parseMarkup, textContent, type MarkupNode } from "../../../../test/markup";
import { ChannelStart } from "./ChannelStart";
import { DeliveryTickArt } from "./DeliveryTickArt";
import { LinkMap } from "./LinkMap";
import { SpaceHeader } from "./SpaceHeader";
import { SpaceSwitcher } from "./SpaceSwitcher";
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

function space(spaceId: string, name: string, extra: Partial<SwitcherSpaceItem> = {}): SwitcherSpaceItem {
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

function switcherProps(items: SwitcherItem[], currentId: string | null): SwitcherProps {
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
        onDragStart: noop,
      };
    },
  };
}

describe("Aperture lens row", () => {
  const items: SwitcherItem[] = [
    space("tokyo", "Tokyo Crew", { unread: 4 }),
    space("istanbul", "Istanbul", { unread: 2 }),
    space("night", "Night Shift", { attention: 120 }),
    space("fjord", "Fjord Walkers", { refreshing: true, voiceLive: true }),
    { kind: "create", id: "create" },
  ];

  it("draws every Space as a lens with a soft and a sharp picture, the current one without badges", () => {
    const root = parseMarkup(render(<SpaceSwitcher {...switcherProps(items, "space:tokyo")} />));
    const lenses = findAll(root, { "data-scope": "switcher", "data-part": "item", "data-kind": "space" });
    expect(lenses).toHaveLength(4);
    for (const lens of lenses) {
      expect(findAll(lens, { "data-scope": "lens-aperture", "data-part": "lens" })).toHaveLength(1);
      expect(findAll(lens, { "data-scope": "lens-aperture", "data-part": "lens-soft" })).toHaveLength(1);
    }
    expect(lenses[0].attrs["aria-current"]).toBe("page");
    expect(findAll(lenses[0], { "data-part": "badge" })).toHaveLength(0);
  });

  it("marks unread with an ink dot, mentions with a count (99+ past 99), voice and refreshing", () => {
    const root = parseMarkup(render(<SpaceSwitcher {...switcherProps(items, "space:tokyo")} />));
    const lenses = findAll(root, { "data-scope": "switcher", "data-part": "item", "data-kind": "space" });
    expect(findAll(lenses[1], { "data-part": "badge", "data-kind": "dot" })).toHaveLength(1);
    const count = findAll(lenses[2], { "data-part": "badge", "data-kind": "count" });
    expect(count.map(textContent)).toEqual(["99+"]);
    expect(findAll(lenses[3], { "data-part": "voice" })).toHaveLength(1);
    expect(findAll(lenses[3], { "data-part": "sync-ring" })).toHaveLength(1);
  });

  it("scrolls its lenses instead of hiding any, with create and join pinned after the row (no More)", () => {
    const root = parseMarkup(render(<SpaceSwitcher {...switcherProps(items, "space:tokyo")} />));
    const list = findAll(root, { "data-scope": "switcher", "data-part": "list" })[0];
    const actions = findAll(root, { "data-scope": "switcher", "data-part": "actions" })[0];
    expect(list.attrs["data-scroller"]).toBe("");
    const inList = findAll(list, { "data-scope": "switcher", "data-part": "entry" }).map((entry) => entry.attrs["data-kind"]);
    expect(inList.every((kind) => kind === "space" || kind === "group")).toBe(true);
    const pinned = findAll(actions, { "data-scope": "switcher", "data-part": "entry" }).map((entry) => entry.attrs["data-kind"]);
    expect(pinned.every((kind) => kind === "create" || kind === "join")).toBe(true);
    expect(findAll(root, { "data-kind": "more" })).toHaveLength(0);
    expect(findAll(root, { "data-overflow": "" })).toHaveLength(0);
  });
});

describe("Aperture Space identity", () => {
  const props = { space: { id: "s", name: "Tokyo Crew", code: "TKY" }, place: defaultSpacePlace("s") };

  it("shows the here count only when presence is known, and keeps one live status line", () => {
    const quietMarkup = render(<SpaceHeader {...props} status="ready" />);
    expect(hasPart(quietMarkup, "space-header", "here")).toBe(false);
    const quiet = parseMarkup(quietMarkup);
    const status = findAll(quiet, { "data-part": "status" })[0];
    expect(status.attrs.role).toBe("status");
    expect(textContent(status)).toBe("");
    const known = render(
      <SpaceHeader {...props} status="refreshing" facts={{ syncing: null, members: 38, online: 5, peers: null }} />,
    );
    expect(textContent(findAll(parseMarkup(known), { "data-part": "members" })[0])).toBe("38 members");
    expect(textContent(findAll(parseMarkup(known), { "data-part": "here" })[0])).toBe("5 here");
    expect(findAll(parseMarkup(known), { "data-part": "sep" })).toHaveLength(1);
    expect(textContent(findAll(parseMarkup(known), { "data-part": "status" })[0])).toBe("Refreshing\u2026");
  });

  it("makes the name the Space menu's button, named by the menu, with its chevron", () => {
    const markup = render(
      <SpaceHeader
        {...props}
        status="ready"
        menu={{ label: "Tokyo Crew menu", items: [{ id: "invite", label: "Invite", onSelect: () => undefined }] }}
      />,
    );
    const title = findAll(parseMarkup(markup), { "data-scope": "space-header", "data-part": "title" })[0];
    expect(title.tag).toBe("button");
    expect(title.attrs["aria-label"]).toBe("Tokyo Crew menu");
    expect(title.attrs["aria-haspopup"]).toBe("menu");
    expect(hasPart(markup, "space-header", "chevron")).toBe(true);
    const plain = render(<SpaceHeader {...props} status="ready" />);
    expect(findAll(parseMarkup(plain), { "data-scope": "space-header", "data-part": "title" })[0].tag).toBe("div");
    expect(hasPart(plain, "space-header", "meta")).toBe(false);
  });

  it("offers Retry after a failed refresh, in Turkish too", () => {
    const markup = render(<SpaceHeader {...props} status="error" onRetry={() => undefined} />, "tr");
    expect(markup).toContain("Yenilenemedi");
    expect(markup).toContain("Yeniden dene");
  });

  it("keeps one live status region and the same member facts through refresh and failure", () => {
    for (const locale of ["en", "tr"] as const) {
      for (const state of ["ready", "refreshing", "error"] as const) {
        const markup = render(
          <SpaceHeader
            {...props}
            status={state}
            facts={{ syncing: null, members: 38, online: 5, peers: null }}
            onRetry={() => undefined}
          />,
          locale,
        );
        const root = parseMarkup(markup);
        const regions = findAll(root, { "data-part": "status", role: "status" });
        expect(regions).toHaveLength(1);
        expect(regions[0].attrs["data-state"]).toBe(state);
        expect(findAll(root, { "data-part": "members" })).toHaveLength(1);
        expect(findAll(root, { "data-part": "here" })).toHaveLength(1);
        if (state === "ready") expect(textContent(regions[0])).toBe("");
        else expect(textContent(regions[0]).length).toBeGreaterThan(0);
        expect(findAll(regions[0], { "data-scope": "button", "data-part": "root" }))
          .toHaveLength(state === "error" ? 1 : 0);
      }
    }
  });
});

describe("Aperture small decor", () => {
  it("retires the old aperture mark while keeping the product named Hub in both locales", () => {
    for (const locale of ["en", "tr"] as const) {
      for (const size of ["sm", "md", "lg"] as const) {
        const retired = render(<Wordmark size={size} />, locale);
        expect(retired).toBe("");
        expect(parseMarkup(retired).children).toHaveLength(0);
      }
      const product = parseMarkup(render(<DefaultWordmark size="md" />, locale));
      expect(textContent(product)).toBe("Hub");
      expect(findAll(product, { "data-scope": "wordmark", "data-part": "root", lang: "en" })).toHaveLength(1);
    }
  });

  // THEME2: the start is the small glass only; the welcome is the channel view's own line.
  it("draws the channel start as a decorative glass, with no words of its own", () => {
    const markup = render(
      <ChannelStart channel={{ id: "c", name: "genel" }} space={{ id: "s", name: "Istanbul" }} place={defaultSpacePlace("s")} />,
      "tr",
    );
    expect(markup).toContain('aria-hidden="true"');
    expect(markup).toContain('data-part="glass"');
    expect(markup).not.toContain("kanal\u0131na ho\u015f geldin");
  });

  it("draws the check alone when sent and both strokes when delivered", () => {
    const sent = render(<DeliveryTickArt state="sent" />);
    const delivered = render(<DeliveryTickArt state="delivered" />);
    expect(hasPart(sent, "delivery-tick", "first")).toBe(true);
    expect(hasPart(sent, "delivery-tick", "second")).toBe(false);
    expect(hasPart(delivered, "delivery-tick", "second")).toBe(true);
  });

  it("lists the link map's nodes for assistive technology and dashes relayed edges", () => {
    const markup = render(
      <LinkMap
        nodes={[
          { id: "me", kind: "self", label: "You" },
          { id: "emre", kind: "peer", label: "Emre", path: "relayed" },
        ]}
        edges={[{ from: "me", to: "emre", path: "relayed", live: true }]}
      />,
    );
    expect(markup).toContain('data-path="relayed"');
    expect(markup).toContain("<li");
    expect(markup).toContain('data-part="index"');
  });
});
