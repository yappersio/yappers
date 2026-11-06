// The name a call shows for the other person: as People shows a contact (`personName.ts`). Read
// from the canonical snapshot's contacts and the Space member names this session holds, in
// components (`usePeerName`, with People's placeholder) and outside them (`peerNameOf`, for the
// arbiter's questions and the notices, which hold no catalog: the short account id there).

import type { ContactSnapshot } from "../../../bridge/backend";
import { useI18n } from "../../../i18n/I18nProvider";
import { shortId } from "../../../shared/format/shortId";
import { canonicalStore, useCanonicalStore } from "../../../state/canonical/canonicalStore";
import type { CanonicalState } from "../../../state/canonical/canonicalStore";
import {
  contactDisplayName,
  contactKnownName,
  knownMemberNames,
  unnamedContactName,
  useKnownMemberNames,
} from "../../people/personName";
import { scopedSpaceQueryStore } from "../../scopedSpaces/scopedSpaceQueryStore";

/** The contacts of the ready account, else none. */
function contactsOf(state: CanonicalState): readonly ContactSnapshot[] {
  const loadState = state.loadState;
  if (loadState.kind !== "ready" || loadState.snapshot.account.state !== "ready") return [];
  return loadState.snapshot.account.contacts;
}

export function peerNameOf(peerAccountId: string): string {
  const contact = contactsOf(canonicalStore.getState()).find(
    (candidate) => candidate.accountId === peerAccountId,
  );
  const memberNames = knownMemberNames(scopedSpaceQueryStore.getState().entries);
  const known = contact === undefined ? "" : contactKnownName(contact, memberNames);
  return known || shortId(peerAccountId);
}

export function usePeerName(peerAccountId: string): string {
  const contact = useCanonicalStore((state) =>
    contactsOf(state).find((candidate) => candidate.accountId === peerAccountId),
  );
  const memberNames = useKnownMemberNames();
  const { messages } = useI18n();
  return contact === undefined
    ? unnamedContactName({ accountId: peerAccountId, state: "pending" }, messages)
    : contactDisplayName(contact, memberNames, messages);
}
