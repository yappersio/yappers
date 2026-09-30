// Background revalidation keeps cached data quiet until a read takes a second (T52).
// Request generations still change immediately; the delayed status belongs only to that marker.

import type { ScopedQueryEntry } from "./scopedSpaceQueryStore";

export const SCOPED_REFRESH_DELAY_MS = 1_000;

/** Canonical refreshing remains pending for guards even while its presentation is quiet. */
export function scopedRefreshVisible(entry: ScopedQueryEntry | null | undefined): boolean {
  return entry?.status === "refreshing" && entry.refreshVisible !== false;
}

export function createScopedRefreshPolicy(
  read: (key: string) => ScopedQueryEntry | undefined,
  reveal: (key: string, entry: ScopedQueryEntry) => void,
) {
  const timers = new Map<string, ReturnType<typeof setTimeout>>();

  function cancel(key: string) {
    const timer = timers.get(key);
    if (timer !== undefined) clearTimeout(timer);
    timers.delete(key);
  }

  return {
    /** Returns the marker to publish now, keeping first loads and older-page loads distinct. */
    prepare(key: string, next: ScopedQueryEntry): ScopedQueryEntry {
      cancel(key);
      const previous = read(key);
      const marker = next.status === "refreshing" || next.status === "loading";
      if (!marker || previous === undefined) return next;
      if (previous.status === "loadingMore") return { ...next, status: "loadingMore" };
      if (previous.status === "idle" || previous.status === "loading") return next;

      // Empty ready results also revalidate quietly: the fetchers mark them loading.
      const quiet: ScopedQueryEntry = { ...next, status: "refreshing", refreshVisible: false };
      timers.set(key, setTimeout(() => {
        timers.delete(key);
        // Completion, eviction, removal and account switches all replace this exact marker.
        if (read(key) !== quiet) return;
        reveal(key, { ...quiet, refreshVisible: true });
      }, SCOPED_REFRESH_DELAY_MS));
      return quiet;
    },
    cancel,
    clear() {
      for (const key of timers.keys()) cancel(key);
    },
  };
}
