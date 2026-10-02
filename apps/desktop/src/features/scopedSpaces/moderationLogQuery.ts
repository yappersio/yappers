import type { ModerationLogBinding, ModerationLogPage } from "../../bridge/scopedModerationLogBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import type { AppInvalidatedEvent } from "../../bridge/stateEvents";

export interface ModerationLogState {
  phase: "loading" | "ready" | "error" | "unavailable";
  page: ModerationLogPage | null;
  pending: boolean;
  errorCode: string | null;
  /** Records may have arrived since this page was read; Refresh starts over (R2-01). */
  stale: boolean;
}
export interface ModerationLogQueryDependencies {
  /** Exact current account/device/Space/permissions, null without authority. */
  authority(): string | null;
  subscribeAuthority(listener: () => void): () => void;
  listen(listener: (event: AppInvalidatedEvent) => void): Promise<() => void>;
  read(binding: ModerationLogBinding, cursor: string | null): Promise<ModerationLogPage>;
}

/** One visible log; only one bounded native page is retained. An invalidation that can change
 * what the reader may see (account, Space list, or the Space's governance, which also carries every
 * channel access change) removes potentially private rows immediately. A writer-lane-only change
 * (`spaceChannel` alone: messages and their tombstones) keeps the reader's page and marks it stale,
 * so chat in the Space never sends the reader back to the first page. */
export function createModerationLogQuery(binding: ModerationLogBinding, deps: ModerationLogQueryDependencies) {
  let state: ModerationLogState = { phase: "loading", page: null, pending: false, errorCode: null, stale: false };
  let started = false, lifetime = 0, epoch = 0, authority: string | null = null;
  let pending: object | null = null, listening = false, attaching = false;
  let flight: object | null = null;
  let queued: { cursor: string | null } | null = null;
  let stopAuthority: (() => void) | null = null, unlisten: (() => void) | null = null;
  const listeners = new Set<() => void>();
  const publish = (next: ModerationLogState) => { state = next; for (const listener of listeners) listener(); };
  function clear() {
    epoch += 1; pending = null;
    publish({ phase: authority === null ? "unavailable" : "loading", page: null, pending: false, errorCode: null, stale: false });
  }
  async function read(cursor: string | null) {
    if (!started || !listening || authority === null || deps.authority() !== authority) return;
    if (flight !== null) {
      queued = { cursor };
      publish({ phase: "loading", page: null, pending: true, errorCode: null, stale: state.stale });
      return;
    }
    const ticket = {}, mine = epoch, owner = authority;
    pending = ticket; flight = ticket;
    const current = () => started && pending === ticket && mine === epoch && deps.authority() === owner;
    publish({ phase: "loading", page: null, pending: true, errorCode: null, stale: state.stale });
    try {
      const page = await deps.read(binding, cursor);
      if (!current()) return;
      // A native cursor must make forward progress, even if an empty scan page is returned.
      if (cursor !== null && page.nextCursor === cursor) throw new Error("Moderation cursor did not advance");
      // A continuation keeps any staleness seen since the first page; only a fresh start clears it.
      publish({ phase: "ready", page, pending: false, errorCode: null, stale: cursor !== null && state.stale });
    } catch (error) {
      if (current()) publish({ phase: "error", page: null, pending: false, errorCode: commandErrorCode(error), stale: false });
    } finally {
      if (pending === ticket) pending = null;
      if (flight === ticket) {
        flight = null;
        const next = queued; queued = null;
        if (next !== null && started && listening && authority !== null) void read(next.cursor);
      }
    }
  }
  function authorityChanged() {
    const next = deps.authority();
    if (next === authority) return;
    authority = next; clear();
    if (next !== null && listening) void read(null);
  }
  function invalidated(event: AppInvalidatedEvent) {
    if (!started || (event.accountId !== null && event.accountId !== binding.accountId)) return;
    const touches = event.full || event.scopes.some((scope) => scope.kind === "account" || scope.kind === "spaceList" ||
      (scope.kind === "space" && scope.spaceId === binding.spaceId));
    if (!touches) {
      const newRecords = event.scopes.some((scope) => scope.kind === "spaceChannel" && scope.spaceId === binding.spaceId);
      if (newRecords && !state.stale) publish({ ...state, stale: true });
      return;
    }
    authority = deps.authority(); clear();
    if (authority !== null && listening) void read(null);
  }
  async function attach() {
    if (!started || attaching || listening) return;
    attaching = true; const mine = lifetime;
    try {
      const stop = await deps.listen((event) => { if (started && lifetime === mine) invalidated(event); });
      if (!started || lifetime !== mine) { stop(); return; }
      unlisten = stop; listening = true; attaching = false;
      authority = deps.authority(); clear();
      if (authority !== null) void read(null);
    } catch (error) {
      if (!started || lifetime !== mine) return;
      attaching = false;
      publish({ phase: "error", page: null, pending: false, errorCode: commandErrorCode(error), stale: false });
    }
  }
  return {
    getSnapshot: () => state,
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    start() {
      if (started) return;
      started = true; lifetime += 1;
      stopAuthority = deps.subscribeAuthority(authorityChanged);
      authority = deps.authority(); clear(); void attach();
    },
    stop() {
      started = false; lifetime += 1; authority = null; queued = null; clear();
      stopAuthority?.(); unlisten?.(); stopAuthority = null; unlisten = null;
      attaching = false; listening = false;
    },
    refresh() {
      if (!started) return;
      authority = deps.authority(); clear();
      if (listening) void read(null); else void attach();
    },
    next() {
      const cursor = state.page?.nextCursor;
      if (!started || pending !== null || cursor == null) return;
      void read(cursor);
    },
  };
}
