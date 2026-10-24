import { useEffect, useMemo } from "react";
import { useStore } from "zustand";

import type { ContactSnapshot } from "../../bridge/backend";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { SCOPED_SPACE_LIST_KEY, scopedModerationKey } from "../scopedSpaces/scopedSpaceQueryRuntime";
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

const NO_CONTACTS: readonly ContactSnapshot[] = [];

/** Where a decision about an account is made: the Space it is about, and the join link it came through. */
export interface AccountHintContext {
  spaceId?: string | null;
  linkOperationId?: string | null;
}

/**
 * The hints the reader's own records give about `accountId` (`accountHints`), kept current: the
 * snapshot's contacts, the Space list and the Space's bans the app already holds, and the shared
 * Spaces, join links and moderation history `accountRelationsStore` reads on demand.
 */
export function useAccountHints(accountId: string, context: AccountHintContext = {}): AccountHint[] {
  const spaceId = context.spaceId ?? null;
  const linkOperationId = context.linkOperationId ?? null;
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
  const moderation = useStore(scopedSpaceQueryStore, (state) =>
    spaceId === null ? undefined : state.entries[scopedModerationKey(spaceId)],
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
    const bans = moderation?.kind === "moderation" ? (moderation.moderation?.bans ?? []) : [];
    return accountHints({
      accountId,
      localAccountId,
      contact: contacts.find((contact) => contact.accountId === accountId) ?? null,
      sharedSpaces: sharedSpacesOf(membership?.spacesKey === spacesKey ? membership.value : null, known),
      spaceId,
      banned: bans.some((ban) => ban.accountId === accountId),
      history: history === undefined ? NO_HISTORY : spaceHistoryOf(history.value, accountId),
      link:
        creator === undefined
          ? null
          : { creatorAccountId: creator.creatorAccountId, creatorName: linkCreatorName(creator, contacts) },
    });
  }, [
    accountId, contacts, history, linkOperationId, links, localAccountId, membership, moderation, spaceId, spaces,
    spacesKey,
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
