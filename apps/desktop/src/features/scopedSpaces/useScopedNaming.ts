// The naming a Space view hands `scopedAuthor` when its parent does not
// pass one down: the reader's own account and profile name and its
// accepted friends from the canonical snapshot, and the Space display names
// of the Space's members (from the query store, refetched on every Space
// invalidation, so a name updates as soon as a member's card arrives) plus
// any people the caller adds (voice participants carry their own).

import { useMemo } from "react";

import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";

import { scopedMembersKey } from "./scopedSpaceQueryRuntime";
import { useScopedSpaceQuery } from "./scopedSpaceQueryStore";
import { scopedMemberNames, type ScopedAuthorNaming, type ScopedNamedPerson } from "./scopedTimelineAdapter";

const NO_CONTACTS: readonly ContactSnapshot[] = [];
const NO_MEMBERS: readonly ScopedSpaceMember[] = [];
const NO_PEOPLE: readonly ScopedNamedPerson[] = [];

/** The Space's naming for `scopedAuthor`; `people` must be memoised by the caller. */
export function useScopedNaming(
  spaceId: string | null,
  people: readonly ScopedNamedPerson[] = NO_PEOPLE,
): ScopedAuthorNaming {
  const { messages } = useI18n();
  const localAccountId = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.accountId
      : "",
  );
  const localName = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? (state.loadState.snapshot.account.profile?.displayName ?? null)
      : null,
  );
  const contacts = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts
      : NO_CONTACTS,
  );
  const entry = useScopedSpaceQuery(localAccountId, scopedMembersKey(spaceId ?? ""));
  const members = spaceId !== null && entry?.kind === "members" ? entry.members : NO_MEMBERS;
  const memberNames = useMemo(() => scopedMemberNames([...members, ...people]), [members, people]);
  const youLabel = messages.scopedSpaces.authorYou;
  return useMemo(
    () => ({ localAccountId, localName, youLabel, contacts, memberNames }),
    [contacts, localAccountId, localName, memberNames, youLabel],
  );
}
