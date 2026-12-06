// The "My Yapps" list's reader (2026-12-06): the first page when the list opens, the next pages on
// request, and the first page again -- debounced -- whenever a Yapp update may have moved the list.
// A refresh collapses the list to its first page: pages below it were cut at the old order.

import { useCallback, useEffect, useRef, useState } from "react";

import {
  listenMyYappsChanged,
  listMyYappSessions,
  type MyYappSession,
} from "../../bridge/myYappSessionsBridge";
import { appendSessions, MY_SESSIONS_REFRESH_DEBOUNCE_MS } from "./mySessionsModel";

export type MySessionsPhase = "loading" | "ready" | "error";

export interface MySessions {
  sessions: readonly MyYappSession[];
  phase: MySessionsPhase;
  hasMore: boolean;
  loadingMore: boolean;
  loadMore(): void;
  retry(): void;
}

/** Reads the list while `active`; nothing is read or listened to otherwise. */
export function useMySessions(active: boolean): MySessions {
  const [sessions, setSessions] = useState<readonly MyYappSession[]>([]);
  const [phase, setPhase] = useState<MySessionsPhase>("loading");
  const [next, setNext] = useState<string | null>(null);
  const [loadingMore, setLoadingMore] = useState(false);
  // Bumped by every first-page read and by closing: an older answer is dropped.
  const generation = useRef(0);
  const loadingMoreRef = useRef(false);

  const loadFirst = useCallback((keepShown: boolean) => {
    const mine = ++generation.current;
    if (!keepShown) setPhase("loading");
    listMyYappSessions(null).then(
      (page) => {
        if (mine !== generation.current) return;
        setSessions(page.sessions);
        setNext(page.next);
        setPhase("ready");
      },
      () => {
        if (mine !== generation.current) return;
        // A failed refresh keeps what was shown; a failed first read says so.
        if (!keepShown) setPhase("error");
      },
    );
  }, []);

  useEffect(() => {
    if (!active) {
      generation.current += 1;
      return undefined;
    }
    loadFirst(false);
    let timer: ReturnType<typeof setTimeout> | null = null;
    let unlisten: (() => void) | null = null;
    let closed = false;
    void listenMyYappsChanged(() => {
      if (timer !== null) clearTimeout(timer);
      timer = setTimeout(() => {
        timer = null;
        loadFirst(true);
      }, MY_SESSIONS_REFRESH_DEBOUNCE_MS);
    }).then((stop) => {
      if (closed) stop();
      else unlisten = stop;
    }, () => undefined);
    return () => {
      closed = true;
      generation.current += 1;
      if (timer !== null) clearTimeout(timer);
      unlisten?.();
    };
  }, [active, loadFirst]);

  const loadMore = useCallback(() => {
    if (next === null || loadingMoreRef.current) return;
    loadingMoreRef.current = true;
    setLoadingMore(true);
    const mine = generation.current;
    listMyYappSessions(next).then(
      (page) => {
        if (mine !== generation.current) return;
        setSessions((held) => appendSessions(held, page.sessions));
        setNext(page.next);
      },
      () => undefined,
    ).finally(() => {
      loadingMoreRef.current = false;
      setLoadingMore(false);
    });
  }, [next]);

  const retry = useCallback(() => loadFirst(false), [loadFirst]);
  return { sessions, phase, hasMore: next !== null, loadingMore, loadMore, retry };
}
