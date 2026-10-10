// React DEV tracks retain native measures and their component details in User Timing.
// The preview keeps its own bounded numeric profiler; traces still receive each measure.
export const REACT_TIMING_LIMIT = 512;

interface TimingEntry {
  name: string;
  detail?: { devtools?: { track?: string; trackGroup?: string } };
}

/** Clear only React's buffered measures after a batch exceeds the bound. */
export function trimReactTimings(entries: readonly TimingEntry[], clear: (name: string) => void): void {
  const react = entries.filter(entry => entry.detail?.devtools?.track === "Components ⚛" ||
    entry.detail?.devtools?.trackGroup === "Scheduler ⚛");
  if (react.length <= REACT_TIMING_LIMIT) return;
  for (const name of new Set(react.map(entry => entry.name))) clear(name);
}

export function installReactTimingRetention(): void {
  if (typeof PerformanceObserver === "undefined" ||
      !PerformanceObserver.supportedEntryTypes.includes("measure")) return;
  const observer = new PerformanceObserver(() => {
    trimReactTimings(performance.getEntriesByType("measure") as PerformanceMeasure[],
      name => performance.clearMeasures(name));
  });
  observer.observe({ type: "measure", buffered: true });
  const stop = () => {
    observer.disconnect();
    window.removeEventListener("pagehide", stop);
  };
  window.addEventListener("pagehide", stop, { once: true });
  import.meta.hot?.dispose(stop);
}
