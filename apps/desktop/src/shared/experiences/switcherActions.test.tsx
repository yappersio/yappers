// The create and join buttons of every look's switcher (owner 2026-09-30: Relay's rail drew them as
// one dashed "+ JOIN" tile, and a new Space could not be found): two buttons of their own, each
// named in full, neither inside the other, and a word on both or on neither. Rendered with
// renderToStaticMarkup in en and tr, asserted by role, accessible name and anatomy hooks.

import type { ComponentType } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { SpaceSwitcher as DefaultSwitcher } from "../../app/shell/decor-defaults/SpaceSwitcher";
import type { SwitcherItem, SwitcherSpaceItem } from "../../app/shell/switcherModel";
import type { SwitcherItemBindings, SwitcherProps } from "../../app/shell/useSwitcherItem";
import { I18nProvider } from "../../i18n/I18nProvider";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import type { Locale } from "../../i18n/types";
import { defaultSpacePlace } from "../../state/appearance/spaceArtStore";
import { parseMarkup, textContent, type MarkupNode } from "../../test/markup";
import { SpaceSwitcher as HorizonSwitcher } from "./horizon/decor/SpaceSwitcher";
import { SpaceSwitcher as LensSwitcher } from "./lens/decor/SpaceSwitcher";
import { SpaceSwitcher as NightSwitcher } from "./night/decor/SpaceSwitcher";
import { SpaceSwitcher as PixelSwitcher } from "./pixel/decor/SpaceSwitcher";
import { SpaceSwitcher as RelaySwitcher } from "./relay/decor/SpaceSwitcher";
import { SpaceSwitcher as SkySwitcher } from "./sky/decor/SpaceSwitcher";

// Night's switcher reads the window's size to bake its worlds, and a test run has no window.
const WINDOW = vi.hoisted(() => ({ width: 1440, height: 900 }));
vi.mock("../ui/portal/worldBakeQueue", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../ui/portal/worldBakeQueue")>()),
  windowSizeStore: { subscribe: () => () => undefined, getSnapshot: () => WINDOW },
}));

const CATALOGS = { en: enCatalog, tr: trCatalog } as const;

/** The words a look writes on the two buttons, per language; none where it draws glyphs only. */
type Words = Record<Locale, { create: string; join: string }>;

const NO_WORDS: Words = { en: { create: "", join: "" }, tr: { create: "", join: "" } };

const LOOKS: ReadonlyArray<{ look: string; Switcher: ComponentType<SwitcherProps>; words: Words }> = [
  { look: "the default switcher", Switcher: DefaultSwitcher, words: NO_WORDS },
  { look: "Open Sky", Switcher: SkySwitcher, words: NO_WORDS },
  { look: "Night Transit", Switcher: NightSwitcher, words: NO_WORDS },
  { look: "Aperture", Switcher: LensSwitcher, words: NO_WORDS },
  { look: "Horizon", Switcher: HorizonSwitcher, words: NO_WORDS },
  {
    look: "Pixel City",
    Switcher: PixelSwitcher,
    words: { en: { create: "New", join: "Join" }, tr: { create: "Yeni", join: "Kat\u0131l" } },
  },
  {
    look: "Relay",
    Switcher: RelaySwitcher,
    words: {
      en: { create: "New Space", join: "Join" },
      tr: { create: "Yeni Space", join: "Kat\u0131l" },
    },
  },
];

const TOKYO: SwitcherSpaceItem = {
  kind: "space",
  id: "space:tokyo",
  ref: { kind: "space", spaceId: "tokyo" },
  pinned: false,
  folderId: null,
  docked: false,
  spaceId: "tokyo",
  name: "Tokyo Crew",
  place: defaultSpacePlace("tokyo"),
  code: "TCR",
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
};

const ITEMS: SwitcherItem[] = [TOKYO, { kind: "create", id: "create" }, { kind: "join", id: "join" }];

/** The host's bindings for `ITEMS`, named as `SwitcherHost` names them. */
function switcherProps(locale: Locale): SwitcherProps {
  const noop = () => undefined;
  const text = CATALOGS[locale].shell.switcher;
  const names = { space: TOKYO.name, create: text.create, join: text.join } as const;
  return {
    items: ITEMS,
    currentId: TOKYO.id,
    orientation: "horizontal",
    label: CATALOGS[locale].shell.regions.switcher,
    status: "ready",
    onRetry: noop,
    onActivate: noop,
    onPrepare: noop,
    onContextMenu: noop,
    accountId: "account-a",
    itemProps: (index): SwitcherItemBindings => {
      const item = ITEMS[index];
      return {
        ref: noop,
        tabIndex: item.id === TOKYO.id ? 0 : -1,
        "aria-label": item.kind === "group" ? item.id : names[item.kind],
        "aria-current": item.id === TOKYO.id ? "page" : undefined,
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

function render(Switcher: ComponentType<SwitcherProps>, locale: Locale): MarkupNode {
  return parseMarkup(
    renderToStaticMarkup(
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <Switcher {...switcherProps(locale)} />
      </I18nProvider>,
    ),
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

function contains(outer: MarkupNode, inner: MarkupNode): boolean {
  for (let node: MarkupNode | null = inner; node !== null; node = node.parent) {
    if (node === outer) return true;
  }
  return false;
}

/** The create and join buttons of a rendered switcher. */
function actionButtons(root: MarkupNode): { create: MarkupNode; join: MarkupNode } {
  const button = (kind: string) => {
    const found = findAll(root, { "data-scope": "switcher", "data-part": "item", "data-kind": kind });
    expect(found).toHaveLength(1);
    return found[0];
  };
  return { create: button("create"), join: button("join") };
}

describe.each(LOOKS)("$look: the create and join buttons", ({ Switcher, words }) => {
  it.each<Locale>(["en", "tr"])("are two buttons of their own, named in full (%s)", (locale) => {
    const { create, join } = actionButtons(render(Switcher, locale));
    const text = CATALOGS[locale].shell.switcher;
    expect(create.tag).toBe("button");
    expect(join.tag).toBe("button");
    expect(create.attrs.type).toBe("button");
    expect(join.attrs.type).toBe("button");
    expect(create.attrs["aria-label"]).toBe(text.create);
    expect(join.attrs["aria-label"]).toBe(text.join);
    // A button holds no button, and the two do not share one: each has its own hit area.
    expect(contains(create, join)).toBe(false);
    expect(contains(join, create)).toBe(false);
    // Each is a tab stop of the roving group (the current Space holds the one that is 0).
    expect(create.attrs.tabindex).toBe("-1");
    expect(join.attrs.tabindex).toBe("-1");
  });

  it.each<Locale>(["en", "tr"])("write a word on both or on neither (%s)", (locale) => {
    const { create, join } = actionButtons(render(Switcher, locale));
    expect(textContent(create)).toBe(words[locale].create);
    expect(textContent(join)).toBe(words[locale].join);
  });
});
