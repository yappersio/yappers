import { describe, expect, it } from "vitest";

import type { BakeSurface } from "./bakeRecipes";
import { createBakeSurfaceScope } from "./bakeSurfaceScope";

function factory() {
  const made: Array<{ width: number; height: number }> = [];
  return {
    made,
    create(width: number, height: number): BakeSurface {
      const canvas = { width, height };
      made.push(canvas);
      return { canvas: canvas as BakeSurface["canvas"], ctx: {} as BakeSurface["ctx"] };
    },
  };
}

describe("owned bake surface scope", () => {
  it("releases every output and intermediate backing tracked by its factory", () => {
    const owned = factory();
    const scope = createBakeSurfaceScope(owned.create);
    scope.surface(200, 100);
    scope.surface(50, 25);
    expect(owned.made.map(({ width, height }) => [width, height])).toEqual([[200, 100], [50, 25]]);
    scope.close();
    expect(owned.made.map(({ width, height }) => [width, height])).toEqual([[0, 0], [0, 0]]);
  });

  it("closes each backing once and refuses creation after closure", () => {
    const writes: string[] = [];
    let width = 20, height = 10;
    const canvas = {
      get width() { return width; }, set width(value) { width = value; writes.push("width"); },
      get height() { return height; }, set height(value) { height = value; writes.push("height"); },
    };
    const surface: BakeSurface = { canvas: canvas as BakeSurface["canvas"], ctx: {} as BakeSurface["ctx"] };
    const scope = createBakeSurfaceScope(() => surface);
    scope.surface(20, 10);
    scope.surface(20, 10);
    scope.close();
    scope.close();
    expect(writes).toEqual(["width", "height"]);
    expect(() => scope.surface(1, 1)).toThrow("bake surface scope is closed");
  });

  it("still releases earlier surfaces when a later factory call fails", () => {
    const owned = factory();
    const scope = createBakeSurfaceScope((width, height) => {
      if (width === 3) throw new Error("no surface");
      return owned.create(width, height);
    });
    scope.surface(2, 2);
    expect(() => scope.surface(3, 3)).toThrow("no surface");
    scope.close();
    expect(owned.made[0]).toEqual({ width: 0, height: 0 });
  });
});
