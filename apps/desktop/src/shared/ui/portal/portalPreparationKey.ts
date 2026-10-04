interface Rect { x: number; y: number; width: number; height: number }
interface Geometry { nav: { rect: Rect }; stage: { rect: Rect }; context: { rect: Rect } }
/** Other packs keep the original key. Horizon preparations also own the resting boxes they sampled. */
export function portalPreparationKey(viewport: { w: number; h: number; dpr: number }, look: string, geometry: Geometry, horizon: boolean): string {
  const base = `${viewport.w}x${viewport.h}@${viewport.dpr}:${look}`;
  if (!horizon) return base;
  const scalar = (value: number) => Number.isFinite(value) ? String(Math.round(value * 100) / 100) : "unavailable";
  return base + ":" + [geometry.nav, geometry.stage, geometry.context]
    .map(({rect}) => [rect.x,rect.y,rect.width,rect.height].map(scalar).join(",")).join(";");
}
