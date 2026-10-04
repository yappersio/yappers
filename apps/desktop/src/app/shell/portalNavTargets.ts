/** A place's nav box owns its header, body and identity through Horizon travel. Other packs retain their parts. */
export function portalNavTargets<T>(parts: readonly T[], horizonBox: T | null, horizon: boolean): T[] {
  return horizon ? horizonBox === null ? [] : [horizonBox] : [...parts];
}
