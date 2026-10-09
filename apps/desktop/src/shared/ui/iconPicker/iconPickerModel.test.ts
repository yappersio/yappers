import { describe, expect, it } from "vitest";

import { GAME_ICONS } from "../icons/game/icons";
import type { GameIconCategory, GameIconDef, GameIconRegistry } from "../icons/game/types";
import {
  ALL_ICONS,
  CATEGORY_FILTERS,
  countByCategory,
  filterByCategory,
  foldSearchText,
  gridMove,
  moveCategoryFocus,
  resolveActiveIcon,
  searchGameIcons,
} from "./iconPickerModel";

function icon(name: string, category: GameIconCategory, tags: string[]): GameIconDef {
  return { name, category, tags, author: "Test", paths: ["M0 0h1v1z"] };
}

const FIXTURE: GameIconRegistry = {
  crown: icon("Crown", "roles", ["king", "royal", "kral", "tac"]),
  "queen-crown": icon("Queen crown", "roles", ["royal", "kralice"]),
  broadsword: icon("Broadsword", "roles", ["sword", "kilic", "weapon"]),
  "crossed-swords": icon("Crossed swords", "roles", ["duel", "capraz", "kilic"]),
  "fire-spell-cast": icon("Fire spell", "magic", ["flame", "ates", "buyu"]),
  flame: icon("Flame", "nature", ["fire", "ates", "alev"]),
  "wolf-head": icon("Wolf", "creatures", ["howl", "kurt"]),
};

function ids(entries: readonly { id: string }[]): string[] {
  return entries.map((entry) => entry.id);
}

describe("foldSearchText", () => {
  it("lowercases and drops diacritics, so a Turkish keyboard finds the ASCII words", () => {
    expect(foldSearchText("K\u0131l\u0131\u00e7")).toBe("kilic");
    expect(foldSearchText("KILI\u00c7")).toBe("kilic");
    expect(foldSearchText("\u0130stanbul")).toBe("istanbul");
    expect(foldSearchText("\u015eampiyon \u00d6D\u00dcL")).toBe("sampiyon odul");
    expect(foldSearchText("kilic")).toBe("kilic");
  });
});

describe("searchGameIcons", () => {
  it("searches localized names while retaining vendor names, IDs and tags", () => {
    const turkish = { crown: "Taç", "queen-crown": "Vezir tacı" };
    const english = { crown: "Crown", "queen-crown": "Queen crown" };
    expect(ids(searchGameIcons(FIXTURE, "VEZİR", turkish))).toEqual(["queen-crown"]);
    expect(ids(searchGameIcons(FIXTURE, "queen", turkish))).toEqual(["queen-crown"]);
    expect(ids(searchGameIcons(FIXTURE, "royal", turkish))).toEqual(["crown", "queen-crown"]);
    expect(ids(searchGameIcons(FIXTURE, "vezir", english))).toEqual([]);
    expect(ids(searchGameIcons(FIXTURE, "vezir", turkish))).toEqual(["queen-crown"]);
    expect(ids(searchGameIcons(FIXTURE, "howl", turkish))).toEqual(["wolf-head"]);
  });

  it("returns every icon in library order for an empty query", () => {
    expect(ids(searchGameIcons(FIXTURE, ""))).toEqual(Object.keys(FIXTURE));
    expect(ids(searchGameIcons(FIXTURE, "   "))).toEqual(Object.keys(FIXTURE));
  });

  it("matches the name, the id and the search words", () => {
    expect(ids(searchGameIcons(FIXTURE, "wolf"))).toEqual(["wolf-head"]);
    expect(ids(searchGameIcons(FIXTURE, "howl"))).toEqual(["wolf-head"]);
    expect(ids(searchGameIcons(FIXTURE, "king"))).toEqual(["crown"]);
    expect(ids(searchGameIcons(FIXTURE, "head"))).toEqual(["wolf-head"]);
  });

  it("matches a Turkish spelling against the ASCII search words", () => {
    const swords = ["broadsword", "crossed-swords"];
    expect(ids(searchGameIcons(FIXTURE, "k\u0131l\u0131\u00e7"))).toEqual(swords);
    expect(ids(searchGameIcons(FIXTURE, "ATE\u015e"))).toEqual(["fire-spell-cast", "flame"]);
  });

  it("matches part of a word", () => {
    expect(ids(searchGameIcons(FIXTURE, "cro"))).toEqual([
      "crown",
      "queen-crown",
      "crossed-swords",
    ]);
  });

  it("needs every word of the query to match", () => {
    expect(ids(searchGameIcons(FIXTURE, "royal queen"))).toEqual(["queen-crown"]);
    expect(ids(searchGameIcons(FIXTURE, "royal wolf"))).toEqual([]);
  });

  it("finds nothing for a word no icon has", () => {
    expect(searchGameIcons(FIXTURE, "zzz")).toEqual([]);
  });

  it("ranks a name before a search word, and a whole word before part of one", () => {
    // "fire": a name starting with it beats a search word equal to it.
    expect(ids(searchGameIcons(FIXTURE, "fire"))).toEqual(["fire-spell-cast", "flame"]);
    // "sword": crossed-swords starts a name word with it; broadsword has it as a search word.
    expect(ids(searchGameIcons(FIXTURE, "sword"))).toEqual(["crossed-swords", "broadsword"]);
    // "crown": the icon named Crown comes before "Queen crown".
    expect(ids(searchGameIcons(FIXTURE, "crown"))).toEqual(["crown", "queen-crown"]);
  });

  it("searches the shipped library too", () => {
    const found = ids(searchGameIcons(GAME_ICONS, "crown"));
    expect(found[0]).toBe("crown");
    expect(found).toContain("queen-crown");
    expect(ids(searchGameIcons(GAME_ICONS, "kilic"))).toContain("broadsword");
    expect(ids(searchGameIcons(GAME_ICONS, ""))).toHaveLength(Object.keys(GAME_ICONS).length);
  });

  it("indexes a registry once", () => {
    expect(searchGameIcons(FIXTURE, "")).toBe(searchGameIcons(FIXTURE, ""));
  });
});

describe("categories", () => {
  const everything = searchGameIcons(FIXTURE, "");

  it("starts the tabs with All, then the library's categories", () => {
    expect(CATEGORY_FILTERS[0]).toBe(ALL_ICONS);
    expect(CATEGORY_FILTERS).toHaveLength(10);
  });

  it("filters by category and keeps the order", () => {
    expect(ids(filterByCategory(everything, ALL_ICONS))).toEqual(Object.keys(FIXTURE));
    expect(ids(filterByCategory(everything, "roles"))).toEqual([
      "crown",
      "queen-crown",
      "broadsword",
      "crossed-swords",
    ]);
    expect(filterByCategory(everything, "food")).toEqual([]);
  });

  it("counts what each tab would show", () => {
    const counts = countByCategory(everything);
    expect(counts.all).toBe(7);
    expect(counts.roles).toBe(4);
    expect(counts.magic).toBe(1);
    expect(counts.food).toBe(0);
    expect(countByCategory(searchGameIcons(FIXTURE, "kilic")).roles).toBe(2);
    expect(countByCategory(searchGameIcons(FIXTURE, "kilic")).all).toBe(2);
  });
});

describe("moveCategoryFocus", () => {
  it("walks the tabs with Left and Right and wraps at the ends", () => {
    expect(moveCategoryFocus(ALL_ICONS, "ArrowRight")).toBe("roles");
    expect(moveCategoryFocus("roles", "ArrowLeft")).toBe(ALL_ICONS);
    expect(moveCategoryFocus(ALL_ICONS, "ArrowLeft")).toBe("food");
    expect(moveCategoryFocus("food", "ArrowRight")).toBe(ALL_ICONS);
  });

  it("jumps to the first and last tab with Home and End", () => {
    expect(moveCategoryFocus("nature", "Home")).toBe(ALL_ICONS);
    expect(moveCategoryFocus("nature", "End")).toBe("food");
  });

  it("leaves other keys alone", () => {
    expect(moveCategoryFocus("nature", "ArrowDown")).toBeNull();
    expect(moveCategoryFocus("nature", "Enter")).toBeNull();
  });
});

describe("resolveActiveIcon", () => {
  const shown = ["a", "b", "c"];

  it("keeps the option the user moved to while it is shown", () => {
    expect(resolveActiveIcon(shown, "b", "c")).toBe("b");
  });

  it("falls back to the chosen icon, then to the first", () => {
    expect(resolveActiveIcon(shown, "gone", "c")).toBe("c");
    expect(resolveActiveIcon(shown, undefined, "c")).toBe("c");
    expect(resolveActiveIcon(shown, undefined, "gone")).toBe("a");
    expect(resolveActiveIcon(shown, undefined, null)).toBe("a");
  });

  it("has no active option when nothing is shown", () => {
    expect(resolveActiveIcon([], "a", "a")).toBeUndefined();
  });
});

describe("gridMove", () => {
  // Ten cells, four to a row:  0 1 2 3 / 4 5 6 7 / 8 9
  const shape = { count: 10, columns: 4, pageRows: 2 };

  it("moves one cell with Left and Right, and stops at the ends", () => {
    expect(gridMove(5, "ArrowRight", shape)).toBe(6);
    expect(gridMove(5, "ArrowLeft", shape)).toBe(4);
    expect(gridMove(0, "ArrowLeft", shape)).toBe(0);
    expect(gridMove(9, "ArrowRight", shape)).toBe(9);
  });

  it("wraps from a row's last cell to the next row, like reading order", () => {
    expect(gridMove(3, "ArrowRight", shape)).toBe(4);
    expect(gridMove(4, "ArrowLeft", shape)).toBe(3);
  });

  it("moves one row with Up and Down, and stops at the top", () => {
    expect(gridMove(1, "ArrowDown", shape)).toBe(5);
    expect(gridMove(5, "ArrowUp", shape)).toBe(1);
    expect(gridMove(2, "ArrowUp", shape)).toBe(2);
  });

  it("lands on the last cell when Down leaves a shorter last row", () => {
    expect(gridMove(7, "ArrowDown", shape)).toBe(9);
    expect(gridMove(6, "ArrowDown", shape)).toBe(9);
    expect(gridMove(9, "ArrowDown", shape)).toBe(9);
    expect(gridMove(8, "ArrowDown", shape)).toBe(8);
  });

  it("goes to a row's ends with Home and End, and to the grid's with Ctrl", () => {
    expect(gridMove(6, "Home", shape)).toBe(4);
    expect(gridMove(6, "End", shape)).toBe(7);
    expect(gridMove(9, "Home", shape)).toBe(8);
    expect(gridMove(8, "End", shape)).toBe(9);
    expect(gridMove(6, "Home", shape, true)).toBe(0);
    expect(gridMove(6, "End", shape, true)).toBe(9);
  });

  it("pages by whole rows and clamps", () => {
    expect(gridMove(1, "PageDown", shape)).toBe(9);
    expect(gridMove(9, "PageUp", shape)).toBe(1);
    expect(gridMove(2, "PageUp", shape)).toBe(0);
    expect(gridMove(9, "PageDown", shape)).toBe(9);
  });

  it("leaves other keys alone, and an empty grid has nowhere to go", () => {
    expect(gridMove(3, "a", shape)).toBeNull();
    expect(gridMove(3, "Tab", shape)).toBeNull();
    expect(gridMove(0, "ArrowDown", { count: 0, columns: 4, pageRows: 2 })).toBeNull();
  });

  it("copes with a one-column grid and with a stale index", () => {
    const column = { count: 3, columns: 1, pageRows: 2 };
    expect(gridMove(0, "ArrowDown", column)).toBe(1);
    expect(gridMove(2, "ArrowUp", column)).toBe(1);
    expect(gridMove(50, "ArrowLeft", shape)).toBe(8);
    expect(gridMove(-3, "ArrowRight", shape)).toBe(1);
  });
});
