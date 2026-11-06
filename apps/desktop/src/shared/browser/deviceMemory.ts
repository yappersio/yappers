/** The memory at and above which a cache keeps its whole budget (GiB, `navigator.deviceMemory`). */
const FULL_BUDGET_GIB = 8;
/** The smallest share of its budget a cache keeps on the smallest device. */
const MIN_BUDGET_SHARE = 0.25;

/**
 * `navigator.deviceMemory` in GiB (Chromium and Android WebView report it, bucketed and capped at
 * 8), or null where the browser does not tell (WebKit, Firefox).
 */
export function deviceMemory(): number | null {
  if (typeof navigator === "undefined") return null;
  const memory = (navigator as Navigator & { deviceMemory?: unknown }).deviceMemory;
  return typeof memory === "number" && Number.isFinite(memory) && memory > 0 ? memory : null;
}

/**
 * A cache's byte budget for this device: the whole `base` at 8 GiB or more, or where the memory
 * is unknown; in proportion below that, never under a quarter of it.
 */
export function memoryScaledBudget(base: number, memory: number | null = deviceMemory()): number {
  if (memory === null || memory >= FULL_BUDGET_GIB) return base;
  return Math.round(base * Math.max(MIN_BUDGET_SHARE, memory / FULL_BUDGET_GIB));
}
