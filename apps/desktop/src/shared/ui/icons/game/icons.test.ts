import { describe, expect, it } from "vitest";

import { GAME_ICON_AUTHORS, GAME_ICONS_CREDIT } from "./credits";
import curated from "./curated.json";
import { GAME_ICONS } from "./icons";
import { GAME_ICON_CATEGORIES } from "./types";

const ICONS = Object.entries(GAME_ICONS);

/** The background square every source icon starts with; none may survive the build. */
const BACKGROUND_SQUARE = "M0 0h512v512H0z";
const PATH_DATA = /^[Mm][MmLlHhVvCcSsQqTtAaZz0-9\s.,+\-eE]*$/u;

describe("the fantasy icon registry", () => {
  it("holds about 290 icons", () => {
    expect(ICONS.length).toBeGreaterThanOrEqual(280);
    expect(ICONS.length).toBeLessThanOrEqual(300);
  });

  it("keys every icon by a unique kebab-case id", () => {
    const ids = ICONS.map(([id]) => id);
    expect(new Set(ids).size).toBe(ids.length);
    for (const id of ids) expect(id).toMatch(/^[a-z0-9]+(-[a-z0-9]+)*$/u);
  });

  it("names an author on every icon, and credits exactly those authors", () => {
    for (const [id, icon] of ICONS) expect(icon.author.trim(), id).not.toBe("");
    const authors = new Set(ICONS.map(([, icon]) => icon.author));
    expect(new Set(GAME_ICON_AUTHORS.map((author) => author.name))).toEqual(authors);
    for (const author of GAME_ICON_AUTHORS) {
      const drawn = ICONS.filter(([, icon]) => icon.author === author.name);
      expect(author.count, author.name).toBe(drawn.length);
    }
    expect(GAME_ICON_AUTHORS.reduce((sum, author) => sum + author.count, 0)).toBe(ICONS.length);
  });

  it("lists the artists most icons first", () => {
    const counts = GAME_ICON_AUTHORS.map((author) => author.count);
    expect(counts).toEqual([...counts].sort((a, b) => b - a));
  });

  it("carries path data on every icon and no leftover background square", () => {
    for (const [id, icon] of ICONS) {
      expect(icon.paths.length, id).toBeGreaterThan(0);
      for (const d of icon.paths) {
        expect(d, id).toMatch(PATH_DATA);
        expect(d.includes(BACKGROUND_SQUARE), id).toBe(false);
      }
    }
  });

  it("gives every icon a name and lowercase ASCII search words", () => {
    for (const [id, icon] of ICONS) {
      expect(icon.name.trim(), id).not.toBe("");
      expect(icon.tags.length, id).toBeGreaterThan(0);
      expect(new Set(icon.tags).size, id).toBe(icon.tags.length);
      for (const tag of icon.tags) expect(tag, id).toMatch(/^[a-z0-9-]+$/u);
    }
  });

  it("keeps the categories in step with curated.json and fills each one", () => {
    expect(curated.categories.map((category) => category.id)).toEqual([...GAME_ICON_CATEGORIES]);
    for (const category of GAME_ICON_CATEGORIES) {
      const members = ICONS.filter(([, icon]) => icon.category === category);
      expect(members.length, category).toBeGreaterThanOrEqual(15);
    }
  });

  it("is exactly curated.json, in its order", () => {
    expect(ICONS.map(([id]) => id)).toEqual(curated.icons.map((icon) => icon.id));
    for (const entry of curated.icons) {
      const icon = GAME_ICONS[entry.id];
      expect(icon.name).toBe(entry.name);
      expect(icon.category).toBe(entry.category);
      expect(icon.tags).toEqual(entry.tags);
      const frame = (entry as { frame?: number[] }).frame;
      expect(icon.viewBox).toBe(frame === undefined ? undefined : `${frame.join(" ")} ${frame[2]}`);
    }
  });
});

describe("the credit line", () => {
  it("names the site and the license with their addresses", () => {
    expect(GAME_ICONS_CREDIT.site).toBe("game-icons.net");
    expect(GAME_ICONS_CREDIT.siteUrl).toBe("https://game-icons.net");
    expect(GAME_ICONS_CREDIT.license).toBe("CC BY 3.0");
    expect(GAME_ICONS_CREDIT.licenseUrl).toBe("https://creativecommons.org/licenses/by/3.0/");
  });
});
