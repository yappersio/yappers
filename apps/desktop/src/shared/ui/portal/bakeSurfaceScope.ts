import type { BakeSurface } from "./bakeRecipes";

/** Release a backing owned by this caller; never pass cache inputs or a live returned canvas. */
export function releaseBakeSurface(canvas: { width: number; height: number }): void {
  if (canvas.width !== 0) canvas.width = 0;
  if (canvas.height !== 0) canvas.height = 0;
}

/**
 * A bake's private scratch factory. Keep it open until its last awaited snapshot/encode settles,
 * then close in finally. Only surfaces made by this factory are owned by the scope.
 */
export function createBakeSurfaceScope<Surface extends BakeSurface>(
  factory: (width: number, height: number) => Surface,
): { surface(width: number, height: number): Surface; close(): void } {
  const canvases = new Set<Surface["canvas"]>();
  let closed = false;
  return {
    surface(width, height) {
      if (closed) throw new Error("bake surface scope is closed");
      const made = factory(width, height);
      canvases.add(made.canvas);
      return made;
    },
    close() {
      if (closed) return;
      closed = true;
      for (const canvas of canvases) releaseBakeSurface(canvas);
      canvases.clear();
    },
  };
}
