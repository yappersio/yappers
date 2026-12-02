// The community list's screen state, shared by Settings > Relays and Settings > Mailbox: the
// list read once as the screen opens (the host refreshes an hour-old cache), a manual refresh,
// and latency checks that run only on the person's click, one at a time, never in privacy mode.

import { useCallback, useEffect, useRef, useState } from "react";

import { connectionPrivacyStore, loadConnectionPrivacy } from "../connectionPrivacy/connectionPrivacyStore";
import {
  getCommunityCatalog,
  type CommunityCheck,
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

/** One entry's latency: being checked, answered after `ms`, or silent. */
export type ListedProbe = { kind: "checking" } | { kind: "answered"; ms: number } | { kind: "down" };

/**
 * Whether a check may run now, read live from the backend at the moment of the click: only the
 * standard connection mode. A check connects to the listed relay or mailbox itself, which privacy
 * mode (and the local-only network) never does for a service the person has not chosen.
 */
export async function liveChecksAllowed(): Promise<boolean> {
  await loadConnectionPrivacy();
  const settings = connectionPrivacyStore.getState().settings;
  return settings !== null && settings.applies && settings.connectionPrivacy === "standard";
}

export interface ListedChecks<Entry> {
  results: ReadonlyMap<string, ListedProbe>;
  /** Checks run only on the person's action, one at a time. */
  check(entry: Entry): void;
  checkAll(entries: readonly Entry[]): void;
  /** The last click found checks not allowed (privacy mode or the local network). */
  blocked: boolean;
}

/**
 * Latency checks on demand: nothing runs on its own. Each click first reads the live endpoint
 * mode (`allowed`); a check queued behind others reads it again before it starts.
 */
export function useListedChecks<Entry>(
  key: (entry: Entry) => string,
  probe: (entry: Entry) => Promise<CommunityCheck>,
  allowed: () => Promise<boolean> = liveChecksAllowed,
): ListedChecks<Entry> {
  const [results, setResults] = useState<ReadonlyMap<string, ListedProbe>>(new Map());
  const [blocked, setBlocked] = useState(false);
  const live = useRef(true);
  const queue = useRef<Promise<void>>(Promise.resolve());
  useEffect(() => {
    live.current = true;
    return () => {
      live.current = false;
    };
  }, []);

  const runOne = useCallback(async (entry: Entry) => {
    if (!live.current) return;
    const id = key(entry);
    const refuse = () => {
      if (!live.current) return;
      setBlocked(true);
      setResults((held) => {
        const next = new Map(held);
        next.delete(id);
        return next;
      });
    };
    if (!(await allowed())) {
      refuse();
      return;
    }
    if (!live.current) return;
    setBlocked(false);
    setResults((held) => new Map(held).set(id, { kind: "checking" }));
    let next: ListedProbe;
    try {
      const answer = await probe(entry);
      // The backend's own guard: it read the mode itself and dialed nothing.
      if (answer === "refused") {
        refuse();
        return;
      }
      next = answer === null ? { kind: "down" } : { kind: "answered", ms: answer };
    } catch {
      next = { kind: "down" };
    }
    if (live.current) setResults((held) => new Map(held).set(id, next));
  }, [allowed, key, probe]);

  const enqueue = useCallback((entries: readonly Entry[]) => {
    for (const entry of entries) {
      queue.current = queue.current.then(() => runOne(entry));
    }
  }, [runOne]);

  return { results, blocked, check: (entry) => enqueue([entry]), checkAll: enqueue };
}
