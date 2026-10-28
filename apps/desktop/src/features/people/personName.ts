// The name People shows for a contact (owner, 2026-09-28): a blocked,
// ignored or pending contact often carries no profile of its own, so People
// falls back to the best name the UI already holds. A friend keeps the name
// their own profile gives (the name the reader knows them by, as every Space
// view names a friend); anyone else takes a Space member's own display name
// from the member lists this session has read, then the contact's cached
// profile name, then the short account id.

import { useMemo } from "react";
import { useStore } from "zustand";

import type { ContactSnapshot } from "../../bridge/backend";
import { shortId } from "../../shared/format/shortId";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "../scopedSpaces/scopedSpaceQueryStore";

/** Every Space member and voice participant display name the query store holds, by account id (pure). */
export function knownMemberNames(entries: Readonly<Record<string, ScopedQueryEntry>>): ReadonlyMap<string, string> {
  const names = new Map<string, string>();
  const add = (accountId: string, displayName: string | null) => {
    const name = displayName?.trim() ?? "";
    if (name.length > 0 && !names.has(accountId)) names.set(accountId, name);
  };
  for (const entry of Object.values(entries)) {
    if (entry.kind === "members") for (const member of entry.members) add(member.accountId, member.displayName);
    if (entry.kind === "voiceParticipants") {
      for (const participant of entry.participants) add(participant.accountId, participant.displayName);
    }
  }
  return names;
}

/** Known contact/member name, without the directory's short-id fallback. */
export function contactKnownName(
  contact: ContactSnapshot,
  memberNames: ReadonlyMap<string, string>,
): string {
  const own = contact.profile?.displayName.trim() ?? "";
  const member = memberNames.get(contact.accountId)?.trim() ?? "";
  return contact.state === "accepted" ? own || member : member || own;
}

/** The name People shows, including its directory-only id fallback. */
export function contactDisplayName(
  contact: ContactSnapshot,
  memberNames: ReadonlyMap<string, string>,
): string {
  return contactKnownName(contact, memberNames) || shortId(contact.accountId);
}

/** `knownMemberNames` of the query store, kept current. */
export function useKnownMemberNames(): ReadonlyMap<string, string> {
  const entries = useStore(scopedSpaceQueryStore, (state) => state.entries);
  return useMemo(() => knownMemberNames(entries), [entries]);
}
