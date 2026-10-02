// The read behind "Invites you sent" (test round T69): the signed invites, page by page, and the
// codes this device shares, for one reader. A change of the reader's authority (account, device,
// lock, Space, permission) drops what was read at once, and an answer that arrives for an earlier
// reader is never shown. An invalidation of the Space only reads again (R3-07): the rows stay on
// screen until the new answer replaces them, a burst of events coalesces into the running read and
// one rerun, and the rerun covers every page already read. Only bounded native pages are held.

import type { SpaceShortCode } from "../../bridge/shortCodesBridge";
import type {
  TargetedInviteRow,
  TargetedInvitesBinding,
  TargetedInvitesPage,
} from "../../bridge/scopedTargetedInvitesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import type { AppInvalidatedEvent } from "../../bridge/stateEvents";

/** Pages followed per read before the reader is asked to look further. */
export const SENT_INVITE_PAGES_PER_READ = 4;
/** The most invites held at once. */
export const MAX_SENT_INVITE_ROWS = 400;

export interface SentInvitesState {
  phase: "loading" | "ready" | "error" | "unavailable";
  rows: readonly TargetedInviteRow[];
  codes: readonly SpaceShortCode[];
  /** Some retained records were not read, or could not be. */
  partial: boolean;
  nextCursor: string | null;
  /** A read is on its way (the rows shown stay). */
  pending: boolean;
  errorCode: string | null;
}

export interface SentInvitesQueryDependencies {
  /** The exact current authority (`sentInvitesAuthority`), null without it. */
  authority(): string | null;
  subscribeAuthority(listener: () => void): () => void;
  listen(listener: (event: AppInvalidatedEvent) => void): Promise<() => void>;
  read(binding: TargetedInvitesBinding, cursor: string | null): Promise<TargetedInvitesPage>;
  readCodes(spaceId: string): Promise<readonly SpaceShortCode[]>;
}

export interface SentInvitesQuery {
  getSnapshot(): SentInvitesState;
  subscribe(listener: () => void): () => void;
  start(): void;
  stop(): void;
  /** Reads everything again from the start. */
  refresh(): void;
  /** Follows the cursor of the last read. */
  more(): void;
}

const EMPTY: SentInvitesState = {
  phase: "loading",
  rows: [],
  codes: [],
  partial: false,
  nextCursor: null,
  pending: false,
  errorCode: null,
};

/** Whether `event` can change what `binding` reads. */
export function touchesSentInvites(event: AppInvalidatedEvent, binding: TargetedInvitesBinding): boolean {
  if (event.accountId !== null && event.accountId !== binding.accountId) return false;
  return (
    event.full ||
    event.scopes.some(
      (scope) =>
        scope.kind === "account" ||
        scope.kind === "spaceList" ||
        (scope.kind === "space" && scope.spaceId === binding.spaceId),
    )
  );
}

export function createSentInvitesQuery(
  binding: TargetedInvitesBinding,
  deps: SentInvitesQueryDependencies,
): SentInvitesQuery {
  let state = EMPTY;
  let started = false;
  let listening = false;
  let attaching = false;
  /** The read on its way, and whether a refresh asked for another after it. */
  let flight: object | null = null;
  let again = false;
  /** How many pages the rows on screen span, so a refresh reads them all again. */
  let pagesShown = 0;
  let lifetime = 0;
  let epoch = 0;
  let authority: string | null = null;
  let stopAuthority: (() => void) | null = null;
  let unlisten: (() => void) | null = null;
  const listeners = new Set<() => void>();

  function publish(next: SentInvitesState): void {
    state = next;
    for (const listener of listeners) listener();
  }

  /** Forgets what was read; the next read starts from nothing. */
  function clear(): void {
    epoch += 1;
    flight = null;
    again = false;
    pagesShown = 0;
    publish({ ...EMPTY, phase: authority === null ? "unavailable" : "loading" });
  }

  /**
   * Reads up to `pageLimit` pages from `cursor`: from the start it replaces what is shown, from a
   * cursor it adds to it.
   */
  async function read(cursor: string | null, pageLimit = SENT_INVITE_PAGES_PER_READ): Promise<void> {
    if (!started || !listening || authority === null) return;
    const mine = epoch;
    const owner = authority;
    const ticket = {};
    flight = ticket;
    const current = () => started && mine === epoch && deps.authority() === owner;
    publish({ ...state, pending: true, errorCode: null });
    try {
      const codes = cursor === null ? await deps.readCodes(binding.spaceId) : state.codes;
      if (!current()) return;
      let rows = cursor === null ? [] : [...state.rows];
      let next = cursor;
      let partial = false;
      let pages = 0;
      while (pages < pageLimit) {
        pages += 1;
        const page = await deps.read(binding, next);
        if (!current()) return;
        // A native cursor must move forward, even past a page of nothing.
        if (next !== null && page.nextCursor === next) throw new Error("Invite cursor did not advance");
        const known = new Set(rows.map((row) => row.inviteOperationId));
        rows = [...rows, ...page.rows.filter((row) => !known.has(row.inviteOperationId))];
        next = page.nextCursor;
        partial = partial || (page.partial && page.nextCursor === null);
        if (next === null || rows.length >= MAX_SENT_INVITE_ROWS) break;
      }
      pagesShown = cursor === null ? pages : pagesShown + pages;
      publish({
        phase: "ready",
        rows: rows.slice(0, MAX_SENT_INVITE_ROWS),
        codes,
        partial: partial || next !== null,
        nextCursor: rows.length >= MAX_SENT_INVITE_ROWS ? null : next,
        pending: false,
        errorCode: null,
      });
    } catch (error) {
      if (current()) publish({ ...EMPTY, phase: "error", errorCode: commandErrorCode(error) });
    } finally {
      if (flight === ticket) {
        flight = null;
        if (again) {
          again = false;
          refreshShown();
        }
      }
    }
  }

  /** Reads the span on screen again, keeping it shown until the answer replaces it. */
  function refreshShown(): void {
    if (!started || !listening || authority === null) return;
    if (flight !== null) {
      again = true;
      return;
    }
    void read(null, Math.max(SENT_INVITE_PAGES_PER_READ, pagesShown));
  }

  function reload(): void {
    authority = deps.authority();
    clear();
    if (authority !== null && listening) void read(null);
  }

  function authorityChanged(): void {
    if (deps.authority() !== authority) reload();
  }

  async function attach(): Promise<void> {
    if (attaching || listening) return;
    attaching = true;
    const mine = lifetime;
    try {
      const stop = await deps.listen((event) => {
        if (!started || lifetime !== mine || !touchesSentInvites(event, binding)) return;
        if (deps.authority() === authority) refreshShown();
        else reload();
      });
      if (lifetime !== mine) {
        stop();
        return;
      }
      attaching = false;
      unlisten = stop;
      listening = true;
      reload();
    } catch (error) {
      if (lifetime !== mine) return;
      attaching = false;
      publish({ ...EMPTY, phase: "error", errorCode: commandErrorCode(error) });
    }
  }

  return {
    getSnapshot: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    start() {
      if (started) return;
      started = true;
      lifetime += 1;
      stopAuthority = deps.subscribeAuthority(authorityChanged);
      authority = deps.authority();
      clear();
      void attach();
    },
    stop() {
      started = false;
      lifetime += 1;
      authority = null;
      clear();
      stopAuthority?.();
      unlisten?.();
      stopAuthority = null;
      unlisten = null;
      listening = false;
      attaching = false;
    },
    refresh() {
      if (!started) return;
      if (!listening) void attach();
      else if (authority !== null && deps.authority() === authority && state.phase !== "error") {
        refreshShown();
      } else {
        reload();
      }
    },
    more() {
      if (!started || state.pending || state.phase !== "ready" || state.nextCursor === null) return;
      void read(state.nextCursor);
    },
  };
}
