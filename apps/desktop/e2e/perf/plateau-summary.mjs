// Acceptance is fixed before the run, in post-warm-up units; never fitted to hide observed drift.
export const PLATEAU_LIMITS = {
  heapSlopeMiBPerMinute: 0.02, rendererSlopeMiBPerMinute: 0.25,
  heapWindowDriftMiB: 1, rendererWindowDriftMiB: 16,
  nodeRange: 32, listenerRange: 32, detachedRange: 4,
};

export function linearFit(points) {
  if (points.length < 3) return null;
  const meanX = points.reduce((sum, [x]) => sum + x, 0) / points.length;
  const meanY = points.reduce((sum, [, y]) => sum + y, 0) / points.length;
  const xx = points.reduce((sum, [x]) => sum + (x - meanX) ** 2, 0);
  if (xx === 0) return null;
  const slope = points.reduce((sum, [x, y]) => sum + (x - meanX) * (y - meanY), 0) / xx;
  const intercept = meanY - slope * meanX;
  const residual = points.reduce((sum, [x, y]) => sum + (y - intercept - slope * x) ** 2, 0);
  const standardError = Math.sqrt(residual / (points.length - 2) / xx);
  return { slope, standardError, upper95: slope + 2 * standardError, intercept };
}

const median = values => {
  const sorted = [...values].sort((a, b) => a - b), mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
};
const range = values => Math.max(...values) - Math.min(...values);

export function assessPlateau(rows, complete) {
  if (rows.length < 30 || !complete) return { accepted: false, reason: 'Incomplete 60-minute acceptance series' };
  const metrics = {};
  for (const [name, read, limit, driftLimit] of [
    ['heap', row => row.retained.JSHeapUsedSize / 1048576,
      PLATEAU_LIMITS.heapSlopeMiBPerMinute, PLATEAU_LIMITS.heapWindowDriftMiB],
    ['renderer', row => row.processes.rendererMb,
      PLATEAU_LIMITS.rendererSlopeMiBPerMinute, PLATEAU_LIMITS.rendererWindowDriftMiB],
  ]) {
    const points = rows.map(row => [row.elapsedMs / 60000, read(row)]);
    const full = linearFit(points), tail = linearFit(points.filter(([x]) => x >= 30));
    const windowDrift = median(rows.slice(-10).map(read)) - median(rows.slice(0, 10).map(read));
    metrics[name] = { full, tail, windowDrift,
      accepted: !!full && !!tail && full.upper95 <= limit && tail.upper95 <= limit && windowDrift <= driftLimit };
  }
  for (const [name, values, limit] of [
    ['nodes', rows.map(row => row.dom.nodes), PLATEAU_LIMITS.nodeRange],
    ['listeners', rows.map(row => row.dom.jsEventListeners), PLATEAU_LIMITS.listenerRange],
    ['detached', rows.map(row => row.heap.detachedTotal), PLATEAU_LIMITS.detachedRange],
  ]) metrics[name] = { range: range(values), accepted: range(values) <= limit };
  const resources = rows.map(row => row.inventory.resources);
  for (const [name, values] of [
    ['objectUrls', resources.map(row => row.objectUrls.active)],
    ['workers', resources.map(row => Object.values(row.workers).reduce((sum, count) => sum + count, 0))],
    ['audioContexts', resources.map(row => Object.values(row.audioContexts).reduce((sum, count) => sum + count, 0))],
    ['mockCallbacks', resources.map(row => row.mockCallbacks ?? 0)],
  ]) metrics[name] = { range: range(values), accepted: range(values) <= 1 && values.at(-1) <= values[0] + 1 };
  return { accepted: Object.values(metrics).every(metric => metric.accepted), limits: PLATEAU_LIMITS, metrics };
}
