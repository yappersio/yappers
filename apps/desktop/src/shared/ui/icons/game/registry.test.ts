import { describe, expect, it } from "vitest";

import { GAME_ICONS } from "./icons";
import { gameIconDef, loadGameIcons } from "./registry";

describe("loadGameIcons", () => {
  it("loads the registry once and hands every caller the same promise", async () => {
    const first = loadGameIcons();
    const second = loadGameIcons();
    expect(second).toBe(first);
    expect(await first).toBe(GAME_ICONS);
  });
});

describe("gameIconDef", () => {
  it("finds an icon by its id", () => {
    expect(gameIconDef(GAME_ICONS, "crown")).toBe(GAME_ICONS.crown);
  });

  it("returns null for an unknown id, and never reaches the prototype", () => {
    for (const id of ["nope", "", "__proto__", "constructor", "hasOwnProperty", "toString"]) {
      expect(gameIconDef(GAME_ICONS, id), id).toBeNull();
    }
  });
});
