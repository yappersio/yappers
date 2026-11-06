import { useMemo } from "react";
import type { ContactSnapshot } from "../../bridge/backend";
import type { GroupInfo, GroupPreviewMember } from "../../bridge/groupsBridge";
import { useCanonicalStore, type CanonicalState } from "../../state/canonical/canonicalStore";
import { useGroupsCopy } from "./groupsCopy";

/** The longest member-names fallback a group without a name of its own shows, ellipsis included. */
export const MEMBER_NAMES_MAX = 20;

/** The name the reader knows a member by, or null; never an id. */
export type MemberNamer = (member: GroupPreviewMember) => string | null;

const NO_CONTACTS: readonly ContactSnapshot[] = [];

/**
 * The reader's own names for people first -- a contact's profile name -- then the profile name this
 * device holds of the member.
 */
export function contactNamer(contacts: readonly ContactSnapshot[]): MemberNamer {
  const known = new Map<string, string>();
  for (const contact of contacts) {
    const name = contact.profile?.displayName.trim();
    if (name) known.set(contact.accountId, name);
  }
  return member => known.get(member.accountId) ?? (member.displayName?.trim() || null);
}

/**
 * A group without a name of its own goes by its other members' names, in the given order, joined
 * with ", " and cut to `MEMBER_NAMES_MAX` characters with an ellipsis; members without a known
 * name are left out, so no id ever shows. Null when no name is known.
 */
export function memberNamesLabel(members: readonly GroupPreviewMember[], nameOf: MemberNamer): string | null {
  const names: string[] = [];
  for (const member of members) {
    const name = nameOf(member)?.trim();
    if (name) names.push(name);
    if (names.join(", ").length > MEMBER_NAMES_MAX) break;
  }
  if (names.length === 0) return null;
  const label = [...names.join(", ")];
  return label.length <= MEMBER_NAMES_MAX ? label.join("") : `${label.slice(0, MEMBER_NAMES_MAX - 1).join("").trimEnd()}…`;
}

/**
 * The name a group shows everywhere -- list, header, info, notifications, invites: its own name
 * as typed, else its members' names, else `untitled` ("Group chat").
 */
export function groupLabel(info: Pick<GroupInfo, "name" | "previewMembers">, nameOf: MemberNamer, untitled: string): string {
  return info.name.trim() !== "" ? info.name : memberNamesLabel(info.previewMembers, nameOf) ?? untitled;
}

const selectContacts = (state: CanonicalState) =>
  state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
    ? state.loadState.snapshot.account.contacts : NO_CONTACTS;

/** The reader's namer, from the contacts the account holds. */
export function useMemberNamer(): MemberNamer {
  const contacts = useCanonicalStore(selectContacts);
  return useMemo(() => contactNamer(contacts), [contacts]);
}

/** `groupLabel` with the reader's names and the locale's "Group chat". */
export function useGroupLabel(): (info: Pick<GroupInfo, "name" | "previewMembers">) => string {
  const nameOf = useMemberNamer(), untitled = useGroupsCopy().untitled;
  return useMemo(() => (info: Pick<GroupInfo, "name" | "previewMembers">) => groupLabel(info, nameOf, untitled), [nameOf, untitled]);
}

/** One avatar of a group's stack. */
export interface StackSlot { accountId: string; name: string | null }

/** What a group's avatar stack shows: up to three slots, the last one "+N" when more people are in it. */
export interface GroupStack { members: readonly StackSlot[]; more: number }

/**
 * The other members first -- those with a known name before the rest -- then this account: up to
 * three avatars, or two and a "+N" slot for everyone the avatars leave out. `count` is the group's
 * own member count, this account included.
 */
export function groupStack(others: readonly GroupPreviewMember[], count: number, local: StackSlot, nameOf: MemberNamer): GroupStack {
  const slots = others.map(member => ({ accountId: member.accountId, name: nameOf(member) }));
  const ordered = [...slots.filter(s => s.name !== null), ...slots.filter(s => s.name === null), local];
  const total = Math.max(count, ordered.length);
  if (total <= 3 && ordered.length >= total) return { members: ordered, more: 0 };
  const shown = ordered.slice(0, 2);
  return { members: shown, more: total - shown.length };
}
