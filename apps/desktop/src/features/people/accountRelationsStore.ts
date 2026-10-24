// The records behind an account's hints (`accountRelations.ts`) that the snapshot and the query
// store do not already hold, read on demand and kept for a minute: which of the reader's Spaces an
// account is a member of (one `scopedSpaceMembersById` point read per Space for every account asked
// about in the same tick, one Space at a time), a Space's join links with their creators, and the
// newest page of a Space's moderation log for a reader who may read it. A failed read leaves a fact
// unknown, which shows nothing. Every record belongs to the account that read it and is dropped when
// another becomes active.

import { createStore } from "zustand/vanilla";

import { scopedJoinLinks } from "../../bridge/scopedJoinBridge";
import { scopedModerationLog, type ModerationLogRow } from "../../bridge/scopedModerationLogBridge";
import {
  SCOPED_MEMBER_PAGE_MAX,
  scopedSpaceMembersById,
  type ScopedSpaceSummary,
} from "../../bridge/scopedSpacesBridge";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { moderationLogBinding } from "../scopedSpaces/moderationLogAuthority";
import { scopedSpaceCapabilities } from "../scopedSpaces/scopedSpaceCapabilities";
import { SCOPED_SPACE_LIST_KEY } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "../scopedSpaces/scopedSpaceQueryStore";

/** How long a read stands before the next ask reads it again. */
export const RELATION_FRESH_MS = 60_000;

interface Timed<T> {
  value: T;
  at: number;
}

/** Which of the reader's Spaces an account is in, and the Space list it was read against. */
interface Membership extends Timed<ReadonlySet<string>> {
  spacesKey: string;
}

/** A join link's creator, with the name the Space's member list gives them when this device holds one. */
export interface LinkCreator {
  creatorAccountId: string;
  memberName: string | null;
}

export interface AccountRelationsState {
  /** The account whose records these are. */
  owner: string | null;
  /** By account id: the ids of the reader's Spaces that list them as a member. */
  memberships: Readonly<Record<string, Membership>>;
  /** By Space id, then link operation id. */
  links: Readonly<Record<string, Timed<Readonly<Record<string, LinkCreator>>>>>;
  /** By Space id: its moderation log's newest page. */
  history: Readonly<Record<string, Timed<readonly ModerationLogRow[]>>>;
}

const EMPTY: AccountRelationsState = { owner: null, memberships: {}, links: {}, history: {} };

export const accountRelationsStore = createStore<AccountRelationsState>()(() => EMPTY);

function localAccountId(): string | null {
  const load = canonicalStore.getState().loadState;
  return load.kind === "ready" && load.snapshot.account.state === "ready" ? load.snapshot.account.accountId : null;
}

/** The active account, with the records reset when it is not the one they belong to. */
function activeOwner(): string | null {
  const owner = localAccountId();
  if (accountRelationsStore.getState().owner !== owner) {
    accountRelationsStore.setState({ ...EMPTY, owner });
    pendingMembers.clear();
    flightMembers.clear();
    flightSpaces.clear();
  }
  return owner;
}

function fresh(entry: Timed<unknown> | undefined, now: number): boolean {
  return entry !== undefined && now - entry.at < RELATION_FRESH_MS;
}

/**
 * The Spaces the reader is a member of, once the Space list has been read (a list still loading
 * for the first time says nothing yet); null before.
 */
export function readerSpaces(entry: ScopedQueryEntry | undefined): ScopedSpaceSummary[] | null {
  if (entry?.kind !== "spaceList") return null;
  if (entry.spaces.length === 0 && (entry.status === "idle" || entry.status === "loading")) return null;
  return entry.spaces.filter((space) => space.isMember && !space.archived);
}

/** What a membership read was made against: the reader's Spaces, by id. */
export function spacesKeyOf(spaces: readonly { spaceId: string }[]): string {
  return spaces.map((space) => space.spaceId).sort().join(",");
}

function memberSpaces() {
  return readerSpaces(scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY]);
}

const pendingMembers = new Set<string>();
const flightMembers = new Set<string>();
/** `${kind}:${spaceId}` reads on their way. */
const flightSpaces = new Set<string>();
let flushScheduled = false;

/** Reads which of the reader's Spaces list `accountIds`, unless a fresh read already says. */
export function requestMemberships(accountIds: readonly string[]): void {
  const owner = activeOwner();
  const spaces = memberSpaces();
  if (owner === null || spaces === null) return;
  const now = Date.now();
  const spacesKey = spacesKeyOf(spaces);
  const known = accountRelationsStore.getState().memberships;
  for (const accountId of accountIds) {
    const entry = known[accountId];
    if (accountId === owner || flightMembers.has(accountId)) continue;
    if (fresh(entry, now) && entry?.spacesKey === spacesKey) continue;
    pendingMembers.add(accountId);
  }
  if (pendingMembers.size === 0 || flushScheduled) return;
  flushScheduled = true;
  queueMicrotask(() => {
    flushScheduled = false;
    void flushMemberships(owner);
  });
}

async function flushMemberships(owner: string): Promise<void> {
  const spaces = memberSpaces();
  const asked = [...pendingMembers];
  pendingMembers.clear();
  if (spaces === null || asked.length === 0) return;
  for (const accountId of asked) flightMembers.add(accountId);
  const found = new Map<string, Set<string>>(asked.map((accountId) => [accountId, new Set<string>()]));
  for (const space of spaces) {
    for (let start = 0; start < asked.length; start += SCOPED_MEMBER_PAGE_MAX) {
      try {
        const members = await scopedSpaceMembersById(space.spaceId, asked.slice(start, start + SCOPED_MEMBER_PAGE_MAX));
        for (const member of members) found.get(member.accountId)?.add(space.spaceId);
      } catch {
        // A Space that cannot be read says nothing about anyone.
      }
      if (localAccountId() !== owner) return;
    }
  }
  for (const accountId of asked) flightMembers.delete(accountId);
  const at = Date.now();
  const spacesKey = spacesKeyOf(spaces);
  accountRelationsStore.setState((state) => {
    if (state.owner !== owner) return state;
    const memberships = { ...state.memberships };
    for (const [accountId, spaceIds] of found) memberships[accountId] = { value: spaceIds, at, spacesKey };
    return { memberships };
  });
}

/** Reads `spaceId`'s join links and their creators' names, unless a fresh read holds them. */
export function requestJoinLinks(spaceId: string): void {
  const owner = activeOwner();
  const key = `links:${spaceId}`;
  if (owner === null || flightSpaces.has(key)) return;
  if (fresh(accountRelationsStore.getState().links[spaceId], Date.now())) return;
  flightSpaces.add(key);
  void (async () => {
    let creators: Record<string, LinkCreator> | null = null;
    try {
      const { links } = await scopedJoinLinks(spaceId);
      const ids = [...new Set(links.map((link) => link.creatorAccountId))].slice(0, SCOPED_MEMBER_PAGE_MAX);
      const names = new Map<string, string | null>();
      if (ids.length > 0) {
        try {
          for (const member of await scopedSpaceMembersById(spaceId, ids)) {
            names.set(member.accountId, member.displayName);
          }
        } catch {
          // The creators stay unnamed.
        }
      }
      creators = Object.fromEntries(
        links.map((link) => [
          link.linkOperationId,
          {
            creatorAccountId: link.creatorAccountId,
            memberName: names.get(link.creatorAccountId)?.trim() || null,
          },
        ]),
      );
    } catch {
      // Without the links no request says which one it came through.
    } finally {
      flightSpaces.delete(key);
    }
    if (creators === null || localAccountId() !== owner) return;
    const value = creators;
    accountRelationsStore.setState((state) =>
      state.owner === owner ? { links: { ...state.links, [spaceId]: { value, at: Date.now() } } } : state,
    );
  })();
}

/** Reads the newest page of `spaceId`'s moderation log for a reader the Space lets read it. */
export function requestSpaceHistory(spaceId: string): void {
  const owner = activeOwner();
  const key = `history:${spaceId}`;
  if (owner === null || flightSpaces.has(key)) return;
  if (fresh(accountRelationsStore.getState().history[spaceId], Date.now())) return;
  const space = memberSpaces()?.find((candidate) => candidate.spaceId === spaceId) ?? null;
  const binding = moderationLogBinding(canonicalStore.getState(), spaceId);
  if (space === null || binding === null || !scopedSpaceCapabilities(space).moderationLog) return;
  flightSpaces.add(key);
  void scopedModerationLog(binding)
    .then(
      (page) => page.rows,
      () => null,
    )
    .then((rows) => {
      flightSpaces.delete(key);
      if (rows === null || localAccountId() !== owner) return;
      accountRelationsStore.setState((state) =>
        state.owner === owner ? { history: { ...state.history, [spaceId]: { value: rows, at: Date.now() } } } : state,
      );
    });
}
