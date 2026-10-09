import { renderToStaticMarkup } from "react-dom/server";
import { beforeAll, describe, expect, it } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";
import { enCatalog } from "../../../i18n/catalogs/en";
import { trCatalog } from "../../../i18n/catalogs/tr";
import {
  byRole,
  countRole,
  isPressed,
  isSelected,
  optionValues,
  parseMarkup,
  roleOf,
  textContent,
  type MarkupNode,
} from "../../../test/markup";
import { GAME_ICONS } from "../icons/game/icons";
import { loadGameIcons, type GameIconsLoad } from "../icons/game/registry";
import { GAME_ICON_CATEGORIES } from "../icons/game/types";
import { IconPicker, IconPickerView, type IconPickerViewProps } from "./IconPicker";
import { ALL_ICONS, countByCategory, searchGameIcons } from "./iconPickerModel";

const READY: GameIconsLoad = { status: "ready", icons: GAME_ICONS };
const ICON_COUNT = Object.keys(GAME_ICONS).length;
const en = enCatalog.iconPicker;

function noop(): void {
  return undefined;
}

function view(overrides: Partial<IconPickerViewProps> = {}): string {
  return renderToStaticMarkup(
    <IconPickerView
      load={READY}
      text={en}
      value={null}
      query=""
      category={ALL_ICONS}
      activeId={undefined}
      allowNone
      onQueryChange={noop}
      onCategoryChange={noop}
      onActiveChange={noop}
      onValueChange={noop}
      {...overrides}
    />,
  );
}

function nodesWithRole(html: string, role: string): MarkupNode[] {
  const found: MarkupNode[] = [];
  const walk = (node: MarkupNode) => {
    if (node.tag !== "#text" && roleOf(node) === role) found.push(node);
    node.children.forEach(walk);
  };
  walk(parseMarkup(html));
  return found;
}

describe("IconPickerView", () => {
  it("lists every icon as an option named after it, in the icons listbox", () => {
    const html = view();
    expect(countRole(html, "listbox")).toBe(1);
    expect(optionValues(html, "Icons")).toEqual(Object.keys(GAME_ICONS));
    expect(byRole(html, "option", "Crown")).not.toBeNull();
    expect(byRole(html, "option", "Queen crown")).not.toBeNull();
  });

  it("draws each option's icon from the artwork already in hand", () => {
    const option = byRole(view(), "option", "Crown");
    const svg = option?.children[0];
    expect(svg?.tag).toBe("svg");
    expect(svg?.attrs["data-icon"]).toBe("crown");
    expect(svg?.attrs["data-state"]).toBe("ready");
    expect(svg?.attrs["aria-hidden"]).toBe("true");
  });

  it("marks the chosen icon selected, and only that one", () => {
    const html = view({ value: "crown" });
    expect(isSelected(html, "Crown")).toBe(true);
    expect(isSelected(html, "Queen crown")).toBe(false);
    const options = nodesWithRole(html, "option");
    expect(options.filter((node) => node.attrs["aria-selected"] === "true")).toHaveLength(1);
  });

  it("offers a No icon button that is pressed while no icon is chosen", () => {
    expect(byRole(view(), "button", "No icon")).not.toBeNull();
    expect(isPressed(view({ value: null }), "No icon")).toBe(true);
    expect(isPressed(view({ value: "crown" }), "No icon")).toBe(false);
  });

  it("leaves the No icon button out when the caller does not allow it", () => {
    expect(byRole(view({ allowNone: false }), "button", "No icon")).toBeNull();
  });

  it("gives exactly one option the tab stop: the chosen icon, else the first", () => {
    const stops = (html: string) =>
      nodesWithRole(html, "option")
        .filter((node) => node.attrs.tabindex === "0")
        .map((node) => node.attrs["data-value"]);
    expect(stops(view())).toEqual(["crown"]);
    expect(stops(view({ value: "rose" }))).toEqual(["rose"]);
    expect(stops(view({ value: "rose", activeId: "owl" }))).toEqual(["owl"]);
    expect(stops(view({ value: "rose", activeId: "not-shown" }))).toEqual(["rose"]);
  });

  it("filters by name and search word, best match first, and announces the count", () => {
    const html = view({ query: "dragon" });
    const values = optionValues(html, "Icons");
    expect(values[0]).toBe("dragon");
    expect(values).toEqual(searchGameIcons(GAME_ICONS, "dragon").map((entry) => entry.id));
    expect(textContent(byRole(html, "status") as MarkupNode)).toBe(en.resultCount(values.length));
  });

  it("finds an icon from a Turkish spelling", () => {
    expect(optionValues(view({ query: "k\u0131l\u0131\u00e7" }), "Icons")).toContain("broadsword");
    expect(optionValues(view({ query: "B\u00dcY\u00dc" }), "Icons")).toContain("fire-spell");
  });

  it("shows only the chosen category", () => {
    const html = view({ category: "food" });
    const values = optionValues(html, "Icons");
    expect(values.length).toBeGreaterThan(0);
    for (const value of values) expect(GAME_ICONS[value].category).toBe("food");
    expect(isSelected(html, "Food and fun")).toBe(true);
    expect(isSelected(html, "All")).toBe(false);
  });

  it("combines the query with the category", () => {
    const values = optionValues(view({ query: "cake", category: "food" }), "Icons");
    expect(values).toContain("cake-slice");
    for (const value of values) expect(GAME_ICONS[value].category).toBe("food");
    expect(optionValues(view({ query: "cake", category: "magic" }), "Icons")).toEqual([]);
  });

  it("has a tab for All and one per category, with one tab stop", () => {
    const html = view();
    const tabs = nodesWithRole(html, "tab");
    const filters = [ALL_ICONS, ...GAME_ICON_CATEGORIES];
    expect(tabs.map((tab) => tab.attrs["data-value"])).toEqual(filters);
    expect(tabs.filter((tab) => tab.attrs.tabindex === "0")).toHaveLength(1);
    expect(isSelected(html, "All")).toBe(true);
    expect(byRole(html, "tablist", "Icon categories")).not.toBeNull();
  });

  it("names the tabs after their categories, and gives each category its own icon", () => {
    const html = view();
    for (const name of Object.values(en.categories)) {
      expect(byRole(html, "tab", name), name).not.toBeNull();
    }
    for (const tab of nodesWithRole(html, "tab")) {
      if (tab.attrs["data-value"] === ALL_ICONS) continue;
      const svg = tab.children.find((child) => child.tag === "svg");
      expect(svg?.attrs["data-state"], tab.attrs["data-value"]).toBe("ready");
    }
  });

  it("ties the tabs to one panel that the chosen tab labels", () => {
    const html = view({ category: "nature" });
    const panel = byRole(html, "tabpanel");
    const tabs = nodesWithRole(html, "tab");
    const selected = tabs.find((tab) => tab.attrs["aria-selected"] === "true");
    expect(panel?.attrs["aria-labelledby"]).toBe(selected?.attrs.id);
    for (const tab of tabs) expect(tab.attrs["aria-controls"]).toBe(panel?.attrs.id);
    expect(selected?.attrs["data-value"]).toBe("nature");
  });

  it("shows how many icons each tab holds for the search, and dims the empty ones", () => {
    const query = "sword";
    const counts = countByCategory(searchGameIcons(GAME_ICONS, query));
    const html = view({ query });
    const roles = byRole(html, "tab", en.categoryMatches(en.categories.roles, counts.roles));
    expect(counts.roles).toBeGreaterThan(0);
    expect(roles).not.toBeNull();
    expect(counts.food).toBe(0);
    const food = byRole(html, "tab", en.categoryMatches(en.categories.food, 0));
    expect(food?.attrs["data-empty"]).toBe("");
    expect(roles?.attrs["data-empty"]).toBeUndefined();
    expect(byRole(view(), "tab", en.categories.roles)?.attrs["data-empty"]).toBeUndefined();
  });

  it("says so when nothing matches", () => {
    const html = view({ query: "zzzzzz" });
    expect(countRole(html, "listbox")).toBe(0);
    expect(html).toContain(en.empty);
    expect(byRole(html, "button", "No icon")).not.toBeNull();
  });

  it("keeps the shell and shows a spinner while the artwork loads", () => {
    const html = view({ load: { status: "loading" } });
    expect(countRole(html, "listbox")).toBe(0);
    expect(byRole(html, "status", en.loading)).not.toBeNull();
    expect(countRole(html, "tab")).toBe(10);
    expect(byRole(html, "searchbox")).not.toBeNull();
  });

  it("says so when the artwork could not be loaded", () => {
    const html = view({ load: { status: "failed" } });
    expect(countRole(html, "listbox")).toBe(0);
    expect(html).toContain(en.failed);
  });

  it("names the listbox after the caller's label when given one", () => {
    expect(byRole(view({ label: "Role icon" }), "listbox", "Role icon")).not.toBeNull();
  });

  it("reads Turkish", () => {
    const tr = trCatalog.iconPicker;
    const html = view({ text: tr });
    expect(byRole(html, "button", tr.none)).not.toBeNull();
    expect(byRole(html, "tab", tr.all)).not.toBeNull();
    expect(byRole(html, "tab", tr.categories.creatures)).not.toBeNull();
    expect(byRole(html, "listbox", tr.label)).not.toBeNull();
  });
});

describe("IconPicker", () => {
  beforeAll(async () => {
    await loadGameIcons();
  });

  it("renders the library through the app's catalog", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="tr" systemLanguages={["tr"]}>
        <IconPicker value="crown" onValueChange={noop} />
      </I18nProvider>,
    );
    expect(optionValues(html, "Simgeler")).toHaveLength(ICON_COUNT);
    expect(isSelected(html, trCatalog.iconPicker.names.crown)).toBe(true);
    expect(byRole(html, "button", "Simge yok")).not.toBeNull();
  });
});
