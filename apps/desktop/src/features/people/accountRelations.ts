// What this device can vouch for about someone else's account, wherever the reader decides about it
// (owner, 2026-10-24: a join request showed only a self-chosen name and note, and "we can't trust
// a nickname"): a friendship, a block, the signed invite link a join request came through, the
// Spaces the reader shares with them, and the Space's own record of a ban or a removal. Each hint is
// what the reader's own records say, never what the person wrote about themselves; nothing is
// shown for what is not known; a name is never trusted, only checked against the names the
// reader knows (`nameMatch.ts`). Pure.

import type { ContactSnapshot } from "../../bridge/backend";
import type { ModerationLogRow } from "../../bridge/scopedModerationLogBridge";

export type AccountHint =
  /** Not the reader's friend, under a name that reads as that friend's (`nameMatch.ts`). */
  | { kind: "notFriend"; friendName: string }
  /** A name that reads as a member's of the Space the decision is about, on another account. */
  | { kind: "sameNameMember" }
  /** An accepted friend, by the name their own signed card gives the reader. */
  | { kind: "friend"; name: string | null }
  | { kind: "blocked" }
  /** The join link a request came through, signed by the member who made it. */
  | { kind: "inviteLink"; own: boolean; creatorName: string | null }
  /** The Spaces the reader shares with them, the first by name. */
  | { kind: "sharedSpaces"; first: string; more: number }
  | { kind: "banned" }
  | { kind: "bannedBefore" }
  | { kind: "removedBefore" };

export type AccountHintKind = AccountHint["kind"];

/** A Space of the reader's, as the Space list names it. */
export interface KnownSpace {
  spaceId: string;
  name: string;
}

/** The Space's own record of the account, from its moderation log's newest page. */
export interface SpaceHistory {
  removed: boolean;
  banned: boolean;
}

export const NO_HISTORY: SpaceHistory = { removed: false, banned: false };

export interface AccountFacts {
  accountId: string;
  localAccountId: string;
  /** The reader's contact entry for the account, if any. */
  contact: ContactSnapshot | null;
  /** The reader's Spaces the account is a member of, in the Space list's order; null while unknown. */
  sharedSpaces: readonly KnownSpace[] | null;
  /** The Space the decision is about; it is never counted as shared. */
  spaceId: string | null;
  /** Whether the Space (`spaceId`) bans the account now. */
  banned: boolean;
  history: SpaceHistory;
  /** The join link a request came through, resolved against the Space's links. */
  link: { creatorAccountId: string; creatorName: string | null } | null;
  /** The friend whose name the account shows without being them (`impersonatedFriend`). */
  impersonates: string | null;
  /** Whether the account shows a name that reads as another member's of the Space. */
  sameNameMember: boolean;
}

/**
 * The hints `facts` support, strongest first: a name copied from a friend or a member, a friend,
 * a block, the link, shared Spaces, then a ban or removal.
 */
export function accountHints(facts: AccountFacts): AccountHint[] {
  if (facts.accountId === facts.localAccountId) return [];
  const hints: AccountHint[] = [];
  const contact = facts.contact;
  if (contact?.state !== "accepted") {
    if (facts.impersonates !== null) hints.push({ kind: "notFriend", friendName: facts.impersonates });
    else if (facts.sameNameMember) hints.push({ kind: "sameNameMember" });
  }
  if (contact?.state === "accepted") {
    const name = contact.profile?.displayName.trim() ?? "";
    hints.push({ kind: "friend", name: name.length > 0 ? name : null });
  } else if (contact?.state === "blocked") {
    hints.push({ kind: "blocked" });
  }
  if (facts.link !== null) {
    hints.push({
      kind: "inviteLink",
      own: facts.link.creatorAccountId === facts.localAccountId,
      creatorName: facts.link.creatorName,
    });
  }
  const shared = (facts.sharedSpaces ?? []).filter((space) => space.spaceId !== facts.spaceId);
  if (shared.length > 0) hints.push({ kind: "sharedSpaces", first: shared[0]!.name, more: shared.length - 1 });
  if (facts.banned) hints.push({ kind: "banned" });
  else if (facts.history.banned) hints.push({ kind: "bannedBefore" });
  if (facts.history.removed) hints.push({ kind: "removedBefore" });
  return hints;
}

/** The Spaces of `spaces` whose members `memberOf` lists the account in, in the list's order. */
export function sharedSpacesOf(
  memberOf: ReadonlySet<string> | null,
  spaces: readonly KnownSpace[],
): KnownSpace[] | null {
  if (memberOf === null) return null;
  return spaces.filter((space) => memberOf.has(space.spaceId));
}

/** What a moderation log page says the Space did to `accountId`: a removal or a ban that took effect. */
export function spaceHistoryOf(rows: readonly ModerationLogRow[], accountId: string): SpaceHistory {
  let removed = false;
  let banned = false;
  for (const row of rows) {
    if (row.targetAccountId !== accountId || row.status !== "effective") continue;
    if (row.action === "member_kicked") removed = true;
    if (row.action === "member_banned") banned = true;
  }
  return { removed, banned };
}
