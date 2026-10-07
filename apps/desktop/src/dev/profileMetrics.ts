export interface RenderSample {
  id: string;
  phase: "mount" | "update" | "nested-update";
  actualDuration: number;
  baseDuration: number;
  startTime: number;
  commitTime: number;
}

export const PROFILE_EVENT_LIMIT = 512;
const SCOPE_LIMIT = 16;

/** Bounded numeric metadata only; never stores fibers, props, DOM nodes or message text. */
export function createProfileMetrics() {
  const scopes = new Map<string, {
    commits: number; mounts: number; actualMs: number; baseMs: number; maxActualMs: number;
  }>();
  const events: RenderSample[] = [];
  let dropped = 0;
  return {
    record(sample: RenderSample) {
      if (!Number.isFinite(sample.actualDuration) || !Number.isFinite(sample.baseDuration) ||
        sample.actualDuration < 0 || sample.baseDuration < 0) return;
      const id = sample.id.slice(0, 64);
      if (!scopes.has(id) && scopes.size >= SCOPE_LIMIT) { dropped += 1; return; }
      const scope = scopes.get(id) ?? {
        commits: 0, mounts: 0, actualMs: 0, baseMs: 0, maxActualMs: 0,
      };
      scope.commits += 1;
      scope.mounts += Number(sample.phase === "mount");
      scope.actualMs += sample.actualDuration;
      scope.baseMs += sample.baseDuration;
      scope.maxActualMs = Math.max(scope.maxActualMs, sample.actualDuration);
      scopes.set(id, scope);
      events.push({ ...sample, id });
      if (events.length > PROFILE_EVENT_LIMIT) { events.shift(); dropped += 1; }
    },
    reset() { scopes.clear(); events.length = 0; dropped = 0; },
    read() {
      return { version: 1, dropped, scopes: Object.fromEntries(
        [...scopes].map(([id, value]) => [id, { ...value }]),
      ), events: events.map((event) => ({ ...event })) };
    },
  };
}
