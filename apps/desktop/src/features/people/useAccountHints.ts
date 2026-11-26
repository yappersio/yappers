import { useEffect, useMemo } from "react";
import { useStore } from "zustand";

import type { ContactSnapshot } from "../../bridge/backend";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedMembersKey,
} from "../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import {
  accountHints,
  NO_HISTORY,
  sharedSpacesOf,
  spaceHistoryOf,
  type AccountHint,
  type KnownSpace,
} from "./accountRelations";
import {
  accountRelationsStore,
  readerSpaces,
  requestJoinLinks,
  requestMemberships,
  requestSpaceHistory,
  spacesKeyOf,
} from "./accountRelationsStore";
import { impersonatedFriend, memberNameIndex, nameIndex, sameNameElsewhere } from "./nameMatch";
import { useKnownMemberNames } from "./personName";

const NO_CONTACTS: readonly ContactSnapshot[] = [];

/**
 * Where a decision about an account is made: the Space it is about, the join link it came through,
 * and the name the account shows there (its own words, checked against the names the reader knows).
 */
export interface AccountHintContext {
  spaceId?: string | null;
  linkOperationId?: string | null;
  claimedName?: string | null;
}

/**
 * The hints the reader's own records give about `accountId` (`accountHints`), kept current: the
 * snapshot's contacts, the Space list and the Space's bans the app already holds, and the shared
 * Spaces, join links and moderation history `accountRelationsStore` reads on demand.
 */
export function useAccountHints(accountId: string, context: AccountHintContext = {}): AccountHint[] {
  const spaceId = context.spaceId ?? null;
  const linkOperationId = context.linkOperationId ?? null;
  const claimedName = context.claimedName ?? null;
  const localAccountId = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.accountId
      : null,
  );
  const contacts = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts
      : NO_CONTACTS,
  );
  const spaceList = useStore(scopedSpaceQueryStore, (state) => state.entries[SCOPED_SPACE_LIST_KEY]);
  const members = useStore(scopedSpaceQueryStore, (state) =>
    spaceId === null || claimedName === null ? undefined : state.entries[scopedMembersKey(spaceId)],
  );
  // A pending request row names no Space, so compare its name with every member list this
  // session has read instead of only one Space.
  const knownMemberNames = useKnownMemberNames();
  const allMembers = useMemo(
    () => nameIndex(
      [...knownMemberNames].map(([accountId, name]) => ({ accountId, name })),
    ),
    [knownMemberNames],
  );
  const spaceMemberNames = useMemo(
    () => members?.kind === "members" ? memberNameIndex(members.members) : null,
    [members],
  );
  const membership = useStore(accountRelationsStore, (state) => state.memberships[accountId]);
  const links = useStore(accountRelationsStore, (state) => (spaceId === null ? undefined : state.links[spaceId]));
  const history = useStore(accountRelationsStore, (state) => (spaceId === null ? undefined : state.history[spaceId]));
  const spaces = useMemo(() => readerSpaces(spaceList), [spaceList]);
  const spacesKey = spaces === null ? null : spacesKeyOf(spaces);
  const listReady = spacesKey !== null;

  useEffect(() => {
    if (spacesKey !== null) requestMemberships([accountId]);
  }, [accountId, spacesKey]);
  useEffect(() => {
    if (spaceId !== null && linkOperationId !== null) requestJoinLinks(spaceId);
  }, [linkOperationId, spaceId]);
  useEffect(() => {
    if (spaceId !== null && listReady) requestSpaceHistory(spaceId);
  }, [listReady, spaceId]);

  return useMemo(() => {
    if (localAccountId === null) return [];
    const known: KnownSpace[] = (spaces ?? []).map((space) => ({ spaceId: space.spaceId, name: space.name }));
    const creator = linkOperationId === null ? undefined : links?.value[linkOperationId];
    return accountHints({
      accountId,
      localAccountId,
      contact: contacts.find((contact) => contact.accountId === accountId) ?? null,
      sharedSpaces: sharedSpacesOf(membership?.spacesKey === spacesKey ? membership.value : null, known),
      spaceId,
      history: history === undefined ? NO_HISTORY : spaceHistoryOf(history.value, accountId),
      link:
        creator === undefined
          ? null
          : { creatorAccountId: creator.creatorAccountId, creatorName: linkCreatorName(creator, contacts) },
      impersonates: impersonatedFriend(contacts, accountId, claimedName)?.name ?? null,
      sameNameMember:
        sameNameElsewhere(spaceMemberNames ?? allMembers, accountId, claimedName) !== null,
    });
  }, [
    accountId, allMembers, claimedName, contacts, history, linkOperationId, links, localAccountId,
    members, membership, spaceId, spaceMemberNames, spaces, spacesKey,
  ]);
}

/** A link creator's name as the reader knows them: a friend by their card, else their Space name. */
function linkCreatorName(
  creator: { creatorAccountId: string; memberName: string | null },
  contacts: readonly ContactSnapshot[],
): string | null {
  const friend = contacts.find(
    (contact) => contact.accountId === creator.creatorAccountId && contact.state === "accepted",
  );
  const name = friend?.profile?.displayName.trim() ?? "";
  return name.length > 0 ? name : creator.memberName;
}
