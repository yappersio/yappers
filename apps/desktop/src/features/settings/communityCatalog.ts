// The community list's screen state, shared by Settings > Relays and Settings > Mailbox: the
// list read once as the screen opens (the host refreshes an hour-old cache), a manual refresh,
// and latency probes that run one at a time and only while the screen stays open.

import { useCallback, useEffect, useRef, useState } from "react";

import {
  getCommunityCatalog,
  type CommunityCatalog,
  type CommunityTrigger,
} from "../../bridge/communityCatalogBridge";

export interface CommunityCatalogState {
  catalog: CommunityCatalog | null;
  /** The first read is under way. */
  loading: boolean;
  /** A manual refresh is under way. */
  refreshing: boolean;
  /** The host could not answer at all (not a refresh failure, which `catalog.error` names). */
  failed: boolean;
  refresh(): void;
}

export function useCommunityCatalog(
  read: (trigger: CommunityTrigger) => Promise<CommunityCatalog> = getCommunityCatalog,
): CommunityCatalogState {
  const [catalog, setCatalog] = useState<CommunityCatalog | null>(null);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [failed, setFailed] = useState(false);
  const live = useRef(true);
  const busy = useRef(false);

  const load = useCallback(async (trigger: CommunityTrigger) => {
    if (busy.current) return;
    busy.current = true;
    if (trigger === "manual") setRefreshing(true);
    try {
      const value = await read(trigger);
      if (live.current) {
        setCatalog(value);
        setFailed(false);
      }
    } catch {
      if (live.current) setFailed(true);
    } finally {
      busy.current = false;
      if (live.current) {
        setLoading(false);
        setRefreshing(false);
      }
    }
  }, [read]);

  useEffect(() => {
    live.current = true;
    void load("open");
    return () => {
      live.current = false;
    };
  }, [load]);

  return { catalog, loading, refreshing, failed, refresh: () => void load("manual") };
}

/** One entry's latency: being probed, answered after `ms`, or silent. */
export type ListedProbe = { kind: "checking" } | { kind: "answered"; ms: number } | { kind: "down" };

/**
 * Probes each key once, one after another, while mounted; a new key list probes the new keys.
 * `probe` answers the connect time in ms, or `null` when the entry did not answer.
 */
export function useListedProbes<Entry>(
  entries: readonly Entry[],
  key: (entry: Entry) => string,
  probe: (entry: Entry) => Promise<number | null>,
): ReadonlyMap<string, ListedProbe> {
  const [results, setResults] = useState<ReadonlyMap<string, ListedProbe>>(new Map());
  const keys = entries.map(key).join("\n");
  useEffect(() => {
    let disposed = false;
    const pending = entries.filter((entry) => {
      const held = results.get(key(entry));
      return held === undefined || held.kind === "checking";
    });
    async function run() {
      for (const entry of pending) {
        if (disposed) return;
        const id = key(entry);
        setResults((held) => new Map(held).set(id, { kind: "checking" }));
        let next: ListedProbe;
        try {
          const ms = await probe(entry);
          next = ms === null ? { kind: "down" } : { kind: "answered", ms };
        } catch {
          next = { kind: "down" };
        }
        if (disposed) return;
        setResults((held) => new Map(held).set(id, next));
      }
    }
    void run();
    return () => {
      disposed = true;
    };
    // The entries' keys, not the array's identity, decide new probes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [keys]);
  return results;
}
