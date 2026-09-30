// The name a call shows for the other person: as People shows a contact (`personName.ts`), else
// the short account id. Read from the canonical snapshot's contacts and the Space member names
// this session holds, in components (`usePeerName`) and outside them (`peerNameOf`, for the
// arbiter's questions and the notices).

import type { ContactSnapshot } from "../../../bridge/backend";
import { shortId } from "../../../shared/format/shortId";
import { canonicalStore, useCanonicalStore } from "../../../state/canonical/canonicalStore";
import type { CanonicalState } from "../../../state/canonical/canonicalStore";
import {
  contactDisplayName,
  knownMemberNames,
  useKnownMemberNames,
} from "../../people/personName";
import { scopedSpaceQueryStore } from "../../scopedSpaces/scopedSpaceQueryStore";

/** The contacts of the ready account, else none. */
function contactsOf(state: CanonicalState): readonly ContactSnapshot[] {
  const loadState = state.loadState;
  if (loadState.kind !== "ready" || loadState.snapshot.account.state !== "ready") return [];
  return loadState.snapshot.account.contacts;
}

export function peerDisplayName(
  contact: ContactSnapshot | undefined,
  memberNames: ReadonlyMap<string, string>,
  peerAccountId: string,
): string {
  return contact === undefined ? shortId(peerAccountId) : contactDisplayName(contact, memberNames);
}

export function peerNameOf(peerAccountId: string): string {
  const contact = contactsOf(canonicalStore.getState()).find(
    (candidate) => candidate.accountId === peerAccountId,
  );
  return peerDisplayName(
    contact,
    knownMemberNames(scopedSpaceQueryStore.getState().entries),
    peerAccountId,
  );
}

export function usePeerName(peerAccountId: string): string {
  const contact = useCanonicalStore((state) =>
    contactsOf(state).find((candidate) => candidate.accountId === peerAccountId),
  );
  const memberNames = useKnownMemberNames();
  return peerDisplayName(contact, memberNames, peerAccountId);
}
