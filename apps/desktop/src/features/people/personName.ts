// The name People shows for a contact (decision, 2026-09-28): a blocked,
// ignored or pending contact often carries no profile of its own, so People
// falls back to the best name the UI already holds. A friend keeps the name
// their own profile gives (the name the reader knows them by, as every Space
// view names a friend); anyone else takes a Space member's own display name
// from the member lists this session has read, then the contact's cached
// profile name, then a placeholder: never the raw account id (#58).

import { useCallback, useMemo } from "react";
import { useStore } from "zustand";
import { useShallow } from "zustand/react/shallow";

import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "../scopedSpaces/scopedSpaceQueryStore";
import { knownContactProfile } from "./knownContactProfiles";

export type MemberNameEntry = Extract<ScopedQueryEntry, {
  kind: "members" | "voiceParticipants";
}>;

/** O(query entries): selection never walks a member or participant array. */
export function selectMemberEntries(
  entries: Readonly<Record<string, ScopedQueryEntry>>,
): readonly MemberNameEntry[] {
  return Object.values(entries).filter((entry): entry is MemberNameEntry =>
    entry.kind === "members" || entry.kind === "voiceParticipants",
  );
}

/** The people a member or participant list names, by account id. */
export type MemberNameList = readonly { accountId: string; displayName: string | null }[];

/**
 * The member and participant lists of the query entries: a `useShallow` selection that keeps
 * its identity while an entry changes only its status (a refresh), not its people.
 */
export function selectMemberLists(
  entries: Readonly<Record<string, ScopedQueryEntry>>,
): readonly MemberNameList[] {
  return selectMemberEntries(entries).map(peopleOf);
}

function peopleOf(entry: MemberNameEntry): MemberNameList {
  return entry.kind === "members" ? entry.members : entry.participants;
}

// Query entries may change on every message; only member/voice array identities invalidate names.
let lastPeople: readonly MemberNameList[] = [];
let lastNames: ReadonlyMap<string, string> = new Map();

export function memberNamesFromEntries(
  entries: readonly MemberNameEntry[],
): ReadonlyMap<string, string> {
  return memberNamesFromLists(entries.map(peopleOf));
}

export function memberNamesFromLists(lists: readonly MemberNameList[]): ReadonlyMap<string, string> {
  if (lists.length === lastPeople.length && lists.every((list, i) => list === lastPeople[i])) return lastNames;
  const names = new Map<string, string>();
  for (const people of lists) {
    for (const person of people) {
      const name = person.displayName?.trim() ?? "";
      if (name && !names.has(person.accountId)) names.set(person.accountId, name);
    }
  }
  lastPeople = lists;
  lastNames = names;
  return names;
}

/** Every known member/voice name; callers that subscribe should select entry identities first. */
export function knownMemberNames(
  entries: Readonly<Record<string, ScopedQueryEntry>>,
): ReadonlyMap<string, string> {
  return memberNamesFromEntries(selectMemberEntries(entries));
}

/** Known contact/member name, without the directory's placeholder. */
export function contactKnownName(
  contact: ContactSnapshot,
  memberNames: ReadonlyMap<string, string>,
): string {
  const own = contact.profile?.displayName.trim() ?? "";
  const known = knownContactProfile(contact.accountId)?.displayName.trim() ?? "";
  const member = memberNames.get(contact.accountId)?.trim() ?? "";
  return contact.state === "accepted" ? own || known || member : member || own || known;
}

/** The name People shows, else the placeholder. */
export function contactDisplayName(
  contact: ContactSnapshot,
  memberNames: ReadonlyMap<string, string>,
  messages: MessageCatalog,
): string {
  return contactKnownName(contact, memberNames) || unnamedContactName(contact, messages);
}

/** A friend's own profile name, else the last name this session knew, else the placeholder. */
export function friendName(contact: ContactSnapshot, messages: MessageCatalog): string {
  return contact.profile?.displayName.trim()
    || knownContactProfile(contact.accountId)?.displayName.trim()
    || unnamedContactName(contact, messages);
}

/**
 * #58: the name of a contact whose profile has not arrived yet: "Friend 70FB",
 * the first characters of the id as a tag that tells two apart, never the raw id.
 */
export function unnamedContactName(
  contact: Pick<ContactSnapshot, "accountId" | "state">,
  messages: MessageCatalog,
): string {
  const tag = contact.accountId.slice(0, 4).toUpperCase();
  return contact.state === "accepted"
    ? messages.people.unnamedFriend(tag)
    : messages.people.unnamedPerson(tag);
}

/**
 * The name of an account a request or a call names by its id alone: a contact's as People shows
 * it, else a Space member's, else the last profile this session saw, else the placeholder.
 */
export function accountName(
  accountId: string,
  contacts: readonly ContactSnapshot[],
  memberNames: ReadonlyMap<string, string>,
  messages: MessageCatalog,
): string {
  const contact = contacts.find((entry) => entry.accountId === accountId);
  if (contact !== undefined) return contactDisplayName(contact, memberNames, messages);
  return memberNames.get(accountId)
    ?? (knownContactProfile(accountId)?.displayName.trim()
      || messages.people.unnamedPerson(accountId.slice(0, 4).toUpperCase()));
}

const NO_CONTACTS: readonly ContactSnapshot[] = [];

/** `accountName` of the current contacts and member lists. */
export function useAccountName(): (accountId: string) => string {
  const { messages } = useI18n();
  const names = useKnownMemberNames();
  const contacts = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts
      : NO_CONTACTS);
  return useCallback(
    (accountId) => accountName(accountId, contacts, names, messages),
    [contacts, names, messages],
  );
}

/** `knownMemberNames` of the query store, kept current. */
export function useKnownMemberNames(): ReadonlyMap<string, string> {
  const lists = useStore(scopedSpaceQueryStore, useShallow((state) => selectMemberLists(state.entries)));
  return useMemo(() => memberNamesFromLists(lists), [lists]);
}
