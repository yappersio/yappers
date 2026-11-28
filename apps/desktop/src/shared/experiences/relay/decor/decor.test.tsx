// Markup tests of Relay's decor (design-system 6.6): rendered with
// renderToStaticMarkup in en and tr, asserted by role, accessible name and
// anatomy hooks.

import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { BUILD_VERSION } from "../../../../app/shell/buildInfo";
import type { SwitcherItem, SwitcherSpaceItem } from "../../../../app/shell/switcherModel";
import type { SwitcherItemBindings, SwitcherProps } from "../../../../app/shell/useSwitcherItem";
import { I18nProvider } from "../../../../i18n/I18nProvider";
import { enCatalog } from "../../../../i18n/catalogs/en";
import { trCatalog } from "../../../../i18n/catalogs/tr";
import { defaultSpacePlace } from "../../../../state/appearance/spaceArtStore";
import { byRole, countRole, hasPart, parseMarkup, textContent, type MarkupNode } from "../../../../test/markup";
import type { LinkEdge, LinkNode } from "../../../theme/decorSlots";
import { layoutLinkMap } from "../../../theme/linkMapLayout";
import { buildRouteLine, type JumpGeometry, type JumpText } from "../portal/layers";
import { ChannelStart } from "./ChannelStart";
import { LinkMap, relayFrame, relaySpots } from "./LinkMap";
import { SpaceHeader } from "./SpaceHeader";
import { SpacePeek } from "./SpacePeek";
import { SpaceSwitcher } from "./SpaceSwitcher";
import { Texture } from "./Texture";
import { Texture as DefaultTexture } from "../../../theme/decor-defaults/Texture";

type Locale = "en" | "tr";

function render(element: ReactElement, locale: Locale = "en"): string {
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

/** A DOM stand-in for the portal layer builder (the portal runs outside React). */
interface FakeNode {
  tag: string;
  attrs: Record<string, string>;
  dataset: Record<string, string>;
  style: { values: Record<string, string>; setProperty(name: string, value: string): void };
  children: Array<FakeNode | { textContent: string }>;
  text: string;
  textContent: string;
  append(...nodes: Array<FakeNode | { textContent: string }>): void;
  setAttribute(name: string, value: string): void;
  getAttribute(name: string): string | null;
  removeAttribute(name: string): void;
}

function fakeNode(tag: string): FakeNode {
  const node: FakeNode = {
    tag,
    attrs: {},
    dataset: {},
    style: {
      values: {},
      setProperty(name, value) {
        node.style.values[name] = value;
      },
    },
    children: [],
    text: "",
    get textContent() {
      return node.text + node.children.map((child) => child.textContent).join("");
    },
    set textContent(value) {
      node.text = value;
    },
    append(...nodes) {
      node.children.push(...nodes);
    },
    setAttribute(name, value) {
      if (name.startsWith("data-")) node.dataset[name.slice(5)] = value;
      else node.attrs[name] = value;
    },
    getAttribute(name) {
      return name.startsWith("data-") ? node.dataset[name.slice(5)] ?? null : node.attrs[name] ?? null;
    },
    removeAttribute(name) {
      if (name.startsWith("data-")) delete node.dataset[name.slice(5)];
      else delete node.attrs[name];
    },
  };
  return node;
}

function fakeDocument(locale: "en" | "tr"): Document {
  return {
    documentElement: { lang: locale },
    createElement: fakeNode,
    createTextNode: (text: string) => ({ textContent: text }),
  } as unknown as Document;
}

function fakeParts(root: FakeNode, part: string): FakeNode[] {
  const found: FakeNode[] = [];
  const visit = (node: FakeNode) => {
    if (node.dataset.scope === "relay-portal" && node.dataset.part === part) found.push(node);
    for (const child of node.children) if ("tag" in child) visit(child);
  };
  visit(root);
  return found;
}

function fakePartNames(root: FakeNode): string[] {
  const names: string[] = [];
  const visit = (node: FakeNode) => {
    if (node.dataset.scope === "relay-portal" && node.dataset.part !== undefined) names.push(node.dataset.part);
    for (const child of node.children) if ("tag" in child) visit(child);
  };
  visit(root);
  return names;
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
    canMirror: false,
    ...extra,
  };
}

/** How the host names the create and join items. */
const ACTION_NAMES = enCatalog.shell.switcher;

function switcherProps(items: SwitcherItem[], currentId: string | null): SwitcherProps {
  const noop = () => undefined;
  return {
    items,
    currentId,
    orientation: "vertical",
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
        "aria-label": item.kind === "space" ? item.name : item.kind === "group" ? item.id : ACTION_NAMES[item.kind],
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

const TRIPS: SwitcherItem = {
  kind: "group",
  id: "group:trips",
  folderId: "trips",
  label: "Trips",
  children: [],
  unread: null,
  refreshing: false,
};

describe("Relay portal route", () => {
  const geometry: JumpGeometry = {
    area: { x: 0, y: 0, w: 1_344, h: 860 },
    kx: 1,
    ky: 1,
    card: { x: 12, y: 12, w: 264, h: 156 },
    dpr: 1,
  };
  const text: JumpText = { fromCode: "MSJ", toCode: "HMZ", toLabel: "Hamzalar", local: false };
  const build = (locale: "en" | "tr" = "en", reducedMotion = false) => {
    const route = buildRouteLine(
      fakeDocument(locale),
      geometry,
      text,
      (locale === "en" ? enCatalog : trCatalog).experienceRelay,
      reducedMotion,
    );
    return { block: route.block as unknown as FakeNode, dot: route.dot as unknown as FakeNode, travel: route.travel };
  };

  it("centres both codes and one caption on the rail, with no log rows", () => {
    const { block } = build();
    expect(block.style.values.left).toBe("50%");
    expect(block.style.values.top).toBe("50%");
    expect(fakeParts(block, "route-from")[0].textContent).toBe("MSJ");
    expect(fakeParts(block, "route-to")[0].textContent).toBe("HMZ");
    expect(fakeParts(block, "route-rail")).toHaveLength(1);
    expect(fakeParts(block, "route-dot")).toHaveLength(1);
    expect(fakeParts(block, "route-arrow")).toHaveLength(1);
    expect(fakeParts(block, "route-caption")[0].textContent).toBe("Peer to peer · encrypted");
    expect(fakePartNames(block).filter((part) => part.startsWith("log"))).toEqual([]);
  });

  it("shows the line whole and still under reduced motion", () => {
    expect(build("en", false).dot.style.values.transform).toBe("none");
    expect(build("en", true).dot.style.values.transform).toMatch(/^translateX\(-?[\d.]+px\)$/);
  });

  it("writes the caption in the reader's language and keeps a local route local", () => {
    expect(fakeParts(build("tr").block, "route-caption")[0].textContent).toBe("Eşten eşe · şifreli");
    const local = buildRouteLine(fakeDocument("en"), geometry, { ...text, local: true }, enCatalog.experienceRelay, false);
    expect(fakeParts(local.block as unknown as FakeNode, "route-caption")[0].textContent).toBe("Local · encrypted");
  });
});

describe("Relay door column", () => {
  const items: SwitcherItem[] = [
    space("tokyo", "Tokyo Crew", { unread: 3 }),
    TRIPS,
    space("istanbul", "Istanbul", { unread: 12 }),
    { kind: "create", id: "create" },
    { kind: "join", id: "join" },
    {
      kind: "group",
      id: "group:people",
      folderId: "people",
      label: "People",
      children: [],
      unread: null,
      refreshing: false,
    },
  ];

  it("renders Space and folder tiles as full doors, then create and join pinned under them", () => {
    const html = render(<SpaceSwitcher {...switcherProps(items, "space:tokyo")} />);
    const root = parseMarkup(html);
    const entries = findAll(root, { "data-scope": "switcher", "data-part": "entry" });
    expect(entries.map((entry) => entry.attrs["data-kind"])).toEqual([
      "space",
      "group",
      "space",
      "group",
      "create",
      "join",
    ]);
    // One entry each: neither button is a part of the other's box.
    for (const [index, action] of [[4, "create"], [5, "join"]] as const) {
      const buttons = findAll(entries[index], { "data-door": "action" });
      expect(buttons.map((button) => button.attrs["data-action"])).toEqual([action]);
    }
    expect(byRole(html, "button", "Tokyo Crew")?.attrs["aria-current"]).toBe("page");
    // Unread counts only where known and above zero (the skin hides the current door's).
    const badges = findAll(root, { "data-scope": "relay-door", "data-part": "badge" })
      .filter((badge) => badge.attrs["data-kind"] !== "count").map(textContent);
    expect(badges).toEqual(["3", "12"]);
    const folders = entries.filter((entry) => entry.attrs["data-kind"] === "group");
    expect(folders.every((entry) => findAll(entry, { "data-door": "space" }).length === 1)).toBe(true);
  });

  it("names each button in full and writes its word beside a glyph of its own, in both languages", () => {
    const html = (locale: Locale) => render(<SpaceSwitcher {...switcherProps(items, "space:tokyo")} />, locale);
    const buttons = (locale: Locale) => findAll(parseMarkup(html(locale)), { "data-door": "action" });
    for (const [locale, words] of [
      ["en", ["New", "Join"]],
      ["tr", ["Yeni", "Kat\u0131l"]],
    ] as const) {
      const [create, join] = buttons(locale);
      expect([create.attrs["data-action"], join.attrs["data-action"]]).toEqual(["create", "join"]);
      expect([textContent(create), textContent(join)]).toEqual(words);
      for (const button of [create, join]) {
        // A drawn glyph, then the visible word, which the button's own name stands for.
        expect(button.children.map((child) => child.tag)).toEqual(["svg", "span"]);
        expect(button.children[1].attrs["aria-hidden"]).toBe("true");
      }
    }
    // The name is the host's full one; the visible word is only a shorter form of it.
    const [create, join] = buttons("en");
    expect([create.attrs["aria-label"], join.attrs["aria-label"]]).toEqual([
      "New Space",
      "Join with a code or link",
    ]);
    expect(byRole(html("en"), "button", "New Space")?.attrs["data-action"]).toBe("create");
    expect(byRole(html("en"), "button", "Join with a code or link")?.attrs["data-action"]).toBe("join");
  });

  it("scrolls its doors instead of hiding any, with create and join pinned under them (no More)", () => {
    const root = parseMarkup(render(<SpaceSwitcher {...switcherProps(items, "space:tokyo")} />));
    const doors = findAll(root, { "data-scope": "relay-doors", "data-part": "doors" })[0];
    expect(doors.attrs["data-scroller"]).toBe("");
    expect(findAll(doors, { "data-door": "action" })).toHaveLength(0);
    const pinned = findAll(root, { "data-scope": "switcher", "data-part": "actions" })[0];
    expect(findAll(pinned, { "data-door": "action" })).toHaveLength(2);
    expect(findAll(root, { "data-kind": "more" })).toHaveLength(0);
    expect(findAll(root, { "data-overflow": "" })).toHaveLength(0);
  });

  it("writes the app name as the foot's lime tag in every language", () => {
    const tag = (locale: Locale) =>
      findAll(parseMarkup(render(<SpaceSwitcher {...switcherProps(items, "space:tokyo")} />, locale)), {
        "data-scope": "relay-doors",
        "data-part": "tag",
      })[0];
    expect(textContent(tag("en"))).toBe("Yappers");
    expect(textContent(tag("tr"))).toBe("Yappers");
    expect(tag("tr").children.find((child) => child.tag === "b")?.children[0]?.text).toBe("Yappers");
  });

  it("prints the app's own build version at the foot, beside the barcode", () => {
    const build = findAll(parseMarkup(render(<SpaceSwitcher {...switcherProps(items, "space:tokyo")} />)), {
      "data-scope": "relay-doors",
      "data-part": "build",
    })[0];
    expect(textContent(build)).toBe(`Build ${BUILD_VERSION}`);
  });
});

describe("Relay place card", () => {
  const props = { space: { id: "tokyo", name: "Tokyo Crew", code: "TCR" }, place: defaultSpacePlace("tokyo") };

  it("keeps the meta line and a mounted status region, stating refresh only while it is true", () => {
    const ready = render(<SpaceHeader {...props} status="ready" />);
    expect(hasPart(ready, "space-header", "meta")).toBe(true);
    expect(textContent(byRole(ready, "status") as MarkupNode)).toBe("");
    const refreshing = render(<SpaceHeader {...props} status="refreshing" />);
    expect(textContent(byRole(refreshing, "status") as MarkupNode)).toBe("Refreshing");
    const failed = render(<SpaceHeader {...props} status="error" />, "tr");
    expect(textContent(byRole(failed, "status") as MarkupNode)).toBe("Yenilenemedi");
    expect(byRole(ready, "heading", "Tokyo Crew")).not.toBeNull();
    expect(hasPart(ready, "space-header", "e2ee")).toBe(false);
  });

  it("states only the facts the app reports, in the meta line under the name", () => {
    const bare = parseMarkup(render(<SpaceHeader {...props} status="ready" />));
    expect(findAll(bare, { "data-scope": "space-header", "data-part": "online" })).toHaveLength(0);
    expect(findAll(bare, { "data-scope": "space-header", "data-part": "members" })).toHaveLength(0);
    const facts = { syncing: null, members: 24, online: 7, peers: null };
    const full = parseMarkup(render(<SpaceHeader {...props} status="ready" facts={facts} />));
    expect(textContent(findAll(full, { "data-scope": "space-header", "data-part": "online" })[0])).toBe("7 online");
    expect(textContent(findAll(full, { "data-scope": "space-header", "data-part": "members" })[0])).toBe(
      "24 members",
    );
  });

  it("says the syncing state when the Space is not here yet, in Turkish too", () => {
    const facts = { syncing: "connecting" as const, members: null, online: null, peers: null };
    const en = render(<SpaceHeader {...props} status="ready" facts={facts} />);
    expect(en).toContain("Syncing");
    const tr = render(<SpaceHeader {...props} status="ready" facts={facts} />, "tr");
    expect(tr).toContain("E\u015fitleniyor");
  });

  it("offers Retry only after a failed load", () => {
    expect(byRole(render(<SpaceHeader {...props} status="error" />), "button", "Retry")).toBeNull();
    const failed = render(<SpaceHeader {...props} status="error" onRetry={() => undefined} />);
    expect(byRole(failed, "button", "Retry")).not.toBeNull();
  });

  it("draws no button of its own: the Space menu is the Space nav's, beside Invite (#159)", () => {
    expect(countRole(render(<SpaceHeader {...props} status="ready" />), "button")).toBe(0);
  });
});

describe("Relay Space peek", () => {
  it("lists only real facts: no unread count of zero", () => {
    const html = render(<SpacePeek item={space("tokyo", "Tokyo Crew", { unread: 0, owner: true })} anchor={null} />);
    expect(html).not.toMatch(/0 unread/);
    expect(html).toContain("4 channels");
    expect(html).toContain("Owner");
  });
});

describe("Relay channel origin", () => {
  const props = { channel: { id: "c1", name: "genel" }, space: { id: "tokyo", name: "Tokyo Crew" }, place: defaultSpacePlace("tokyo") };

  // THEME2: the origin is the small lime "#" tile only; the welcome and start line are
  // the channel view's own lines in every look (features/scopedSpaces/ScopedChannelStart).
  it("draws the channel origin as a decorative mark, with no words of its own", () => {
    const root = parseMarkup(render(<ChannelStart {...props} />));
    const start = findAll(root, { "data-scope": "channel-start", "data-part": "root" })[0];
    expect(start.attrs["aria-hidden"]).toBe("true");
    expect(findAll(root, { "data-scope": "channel-start", "data-part": "mark" })).toHaveLength(1);
    expect(textContent(start)).toBe("#");
  });
});

describe("Relay link map", () => {
  const nodes: LinkNode[] = [
    { id: "me", kind: "self", label: "Emre" },
    { id: "a", kind: "peer", label: "Aiko", path: "direct" },
    { id: "b", kind: "peer", label: "Mika", path: "relayed" },
  ];
  const edges: LinkEdge[] = [
    { from: "me", to: "a", path: "direct", live: true },
    { from: "me", to: "b", path: "relayed", live: true },
  ];

  it("carries the reader's own state to its node, so a reader hiding its status is dimmed", () => {
    const selfOf = (html: string) =>
      findAll(parseMarkup(html), { "data-scope": "link-map", "data-part": "node", "data-kind": "self" })[0];
    expect(selfOf(render(<LinkMap nodes={nodes} edges={edges} />)).attrs["data-state"]).toBeUndefined();
    const hidden = render(<LinkMap nodes={[{ ...nodes[0], state: "inactive" }, ...nodes.slice(1)]} edges={edges} />);
    expect(selfOf(hidden).attrs["data-state"]).toBe("inactive");
  });

  it("routes the relayed peer through the diamond and flows dots along every live segment", () => {
    const html = render(<LinkMap nodes={nodes} edges={edges} />);
    expect(hasPart(html, "link-map", "relay")).toBe(true);
    // One segment to Aiko, two through the relay to Mika.
    expect(findAll(parseMarkup(html), { "data-scope": "link-map", "data-part": "flow" })).toHaveLength(3);
    const facts = findAll(parseMarkup(html), { "data-scope": "visually-hidden", "data-part": "root" })[0];
    expect(facts.children.map(textContent)).toEqual(["Emre", "Aiko, direct", "Mika, through a relay"]);
  });

  it("draws no flow for links that are not live", () => {
    const html = render(<LinkMap nodes={nodes} edges={edges.map((edge) => ({ ...edge, live: false }))} />);
    expect(findAll(parseMarkup(html), { "data-scope": "link-map", "data-part": "flow" })).toHaveLength(0);
  });

  it("puts the relay diamond on the relayed peers' side of you", () => {
    const self = { x: 119, y: 78 };
    for (const peer of [{ x: 200, y: 120 }, { x: 30, y: 30 }, { x: 119, y: 10 }]) {
      const relay = relaySpots(self, [peer])[0];
      const towards = (relay.x - self.x) * (peer.x - self.x) + (relay.y - self.y) * (peer.y - self.y);
      expect(towards).toBeGreaterThan(0);
    }
  });

  it("keeps the map centred and the relay diamond inside it at two widths", () => {
    expect(relayFrame(480).labelChars).toBeGreaterThan(relayFrame(238).labelChars);
    for (const width of [238, 480]) {
      const frame = relayFrame(width);
      if (frame.field === undefined) throw new Error("Relay's frame has no field");
      const placed = layoutLinkMap(nodes, frame).nodes;
      const self = placed.find((node) => node.id === "me");
      const peer = placed.find((node) => node.id === "b");
      if (self === undefined || peer === undefined) throw new Error("the map did not place you and Mika");
      expect(self.x).toBe(width / 2);
      const [relay] = relaySpots({ x: self.x, y: self.y }, [{ x: peer.x, y: peer.y }]);
      expect(relay.x).toBeGreaterThanOrEqual(0);
      expect(relay.x).toBeLessThanOrEqual(width);
      expect(relay.y).toBeGreaterThanOrEqual(frame.field.y);
      expect(relay.y).toBeLessThanOrEqual(frame.field.y + frame.field.h);
      const towards = (relay.x - self.x) * (peer.x - self.x) + (relay.y - self.y) * (peer.y - self.y);
      expect(towards).toBeGreaterThan(0);
    }
  });

  // What the state row says is what this device holds with the people on the map.
  describe("state word and legend", () => {
    const me: LinkNode = { id: "me", kind: "self", label: "You" };
    const peer = (id: string, extra: Partial<LinkNode> = {}): LinkNode => ({ id, kind: "peer", label: id, ...extra });
    const link = (to: string, path: LinkEdge["path"], live = false): LinkEdge => ({ from: "me", to, path, live });
    const top = (html: string) => textContent(findAll(parseMarkup(html), { "data-scope": "link-map", "data-part": "top" })[0]);
    const legend = (html: string) => findAll(parseMarkup(html), { "data-scope": "link-map", "data-part": "legend" });

    it("is Live, with the number of links, beside a live direct link -- never Idle", () => {
      const html = render(<LinkMap nodes={[me, peer("sam", { path: "direct" })]} edges={[link("sam", "direct")]} />);
      expect(top(html)).toBe("Link mapLive 1");
      expect(textContent(legend(html)[0])).toBe("Direct 1Relay 0");
    });

    it("counts every link, however the edges are marked live", () => {
      const edges = [link("a", "direct", true), link("b", "relayed"), link("c", "direct")];
      const html = render(<LinkMap nodes={[me, peer("a"), peer("b"), peer("c"), peer("d")]} edges={edges} />);
      expect(top(html)).toBe("Link mapLive 3");
      expect(textContent(legend(html)[0])).toBe("Direct 2Relay 1");
    });

    it("is Idle while people are here and this device holds no link to any, and Connecting while links open", () => {
      const idle = render(<LinkMap nodes={[me, peer("a"), peer("b")]} edges={[]} />);
      expect(top(idle)).toBe("Link mapIdle");
      expect(textContent(legend(idle)[0])).toBe("Direct 0Relay 0");
      const opening = render(<LinkMap nodes={[me, peer("a")]} edges={[link("a", "connecting")]} />);
      expect(top(opening)).toBe("Link mapConnecting");
    });

    it("is Waiting, with the waiting ring and no legend, while nobody but you is here", () => {
      const html = render(<LinkMap nodes={[me]} edges={[]} />);
      expect(top(html)).toBe("Link mapWaiting");
      expect(html).toContain("Waiting for others");
      expect(legend(html)).toHaveLength(0);
    });

    it("counts the devices on a map of your own, and claims no link", () => {
      const devices: LinkNode[] = [
        me,
        { id: "d1", kind: "device", label: "Laptop", state: "active" },
        { id: "d2", kind: "device", label: "Phone", state: "inactive" },
      ];
      const html = render(<LinkMap nodes={devices} edges={[link("d1", null), link("d2", null)]} />);
      expect(top(html)).toBe("Link map3 devices");
      expect(legend(html)).toHaveLength(0);
      expect(html).not.toContain("Waiting for others");
    });

    it("says it in Turkish too", () => {
      const live = render(<LinkMap nodes={[me, peer("a")]} edges={[link("a", "direct")]} />, "tr");
      expect(top(live)).toBe("Ba\u011flant\u0131 haritas\u0131Canl\u0131 1");
      expect(top(render(<LinkMap nodes={[me, peer("a")]} edges={[]} />, "tr"))).toBe("Ba\u011flant\u0131 haritas\u0131Bo\u015fta");
      expect(top(render(<LinkMap nodes={[me]} edges={[]} />, "tr"))).toBe("Ba\u011flant\u0131 haritas\u0131Bekleniyor");
    });

    it("reads a person who is here without a link as online, and one of your devices as yours", () => {
      const html = render(
        <LinkMap
          nodes={[me, peer("Mert"), { id: "d1", kind: "device", label: "Laptop" }]}
          edges={[link("d1", null)]}
        />,
      );
      const facts = findAll(parseMarkup(html), { "data-scope": "visually-hidden", "data-part": "root" })[0];
      expect(facts.children.map(textContent)).toEqual(["You", "Mert, online, no live link", "Laptop, your device"]);
    });
  });

  describe("in a crowd", () => {
    const me: LinkNode = { id: "me", kind: "self", label: "You" };
    const crowd = Array.from({ length: 20 }, (_unused, index): LinkNode => ({
      id: `p${index}`,
      kind: "peer",
      label: index === 3 ? "Maximilian-Alexander" : `Person ${index}`,
      ...(index < 12 ? { path: "direct" as const } : {}),
    }));
    const edges = crowd.filter((node) => node.path !== undefined).map((node): LinkEdge => ({ from: "me", to: node.id, path: "direct", live: false }));

    it("draws seven people, says +N MORE in the corner, and still counts every link", () => {
      const html = render(<LinkMap nodes={[me, ...crowd]} edges={edges} />);
      const root = parseMarkup(html);
      const drawn = findAll(root, { "data-scope": "link-map", "data-part": "node" }).filter((node) => node.attrs["data-kind"] === "peer");
      expect(drawn).toHaveLength(7);
      expect(html).toContain("+13 more");
      expect(html).toContain('text-anchor="end"');
      expect(textContent(findAll(root, { "data-scope": "link-map", "data-part": "top" })[0])).toBe("Link mapLive 12");
      expect(textContent(findAll(root, { "data-scope": "link-map", "data-part": "legend" })[0])).toBe("Direct 12Relay 0");
    });

    it("cuts a long name with an ellipsis and reads it whole", () => {
      const html = render(<LinkMap nodes={[me, ...crowd]} edges={edges} />);
      expect(html).toContain("Maxim\u2026");
      const facts = findAll(parseMarkup(html), { "data-scope": "visually-hidden", "data-part": "root" })[0];
      expect(facts.children.map(textContent)).toContain("Maximilian-Alexander, direct");
      expect(facts.children).toHaveLength(21);
    });
  });
});

describe("Relay texture slot", () => {
  it("draws a seeded, decorative barcode at the asked size, and the default draws nothing", () => {
    const html = render(<Texture kind="barcode" seed="voice-node:a" width={58} height={16} />);
    const svg = parseMarkup(html).children[0];
    expect(svg.attrs["aria-hidden"]).toBe("true");
    expect(svg.attrs.width).toBe("58");
    expect(svg.attrs.height).toBe("16");
    expect(render(<Texture kind="barcode" seed="voice-node:a" width={58} height={16} />)).toBe(html);
    expect(render(<Texture kind="barcode" seed="voice-node:b" width={58} height={16} />)).not.toBe(html);
    expect(render(<DefaultTexture kind="barcode" seed="voice-node:a" width={58} height={16} />)).toBe("");
  });
});
