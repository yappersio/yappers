// Automated accounts (bots, docs/design/bot-accounts.md): an account says it is one in its own
// signed profile, and the cards that carry its profile say so to its friends and to the members
// of its Spaces. A bot reads a Space's messages as a member, so every surface that names it draws
// a BOT badge by the name. The flag is the account's own claim: an honest bot sets it, a modified
// client can leave it out, and moderators can still kick either.

import { useMemo } from "react";
import { useStore } from "zustand";
import { useShallow } from "zustand/react/shallow";

import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "../scopedSpaces/scopedSpaceQueryStore";

/** The member lists of the query entries, kept as the same arrays while their people do not change. */
export function selectMemberRows(
  entries: Readonly<Record<string, ScopedQueryEntry>>,
): readonly (readonly ScopedSpaceMember[])[] {
  const lists: (readonly ScopedSpaceMember[])[] = [];
  for (const entry of Object.values(entries)) if (entry.kind === "members") lists.push(entry.members);
  return lists;
}

/** The accounts any of `lists` marks automated. */
export function botsOfLists(lists: readonly (readonly ScopedSpaceMember[])[]): ReadonlySet<string> {
  const bots = new Set<string>();
  for (const members of lists) for (const member of members) if (member.automated) bots.add(member.accountId);
  return bots;
}

/** The accounts any of `lists` marks AI-operated (docs/design/bot-mcp.md 5.8). */
export function aiBotsOfLists(lists: readonly (readonly ScopedSpaceMember[])[]): ReadonlySet<string> {
  const bots = new Set<string>();
  for (const members of lists) {
    for (const member of members) if (member.automated && member.aiOperated === true) bots.add(member.accountId);
  }
  return bots;
}

/** Whether `accountId` is a bot an AI model operates, read like {@link isBotAccount}. */
export function isAiBotAccount(
  accountId: string,
  contact: ContactSnapshot | null | undefined,
  knownAiBots: ReadonlySet<string>,
): boolean {
  return (contact?.profile?.automated === true && contact.profile.aiOperated === true)
    || knownAiBots.has(accountId);
}

/** Whether `accountId` is a bot: its contact card says so, or a member list this session read does. */
export function isBotAccount(
  accountId: string,
  contact: ContactSnapshot | null | undefined,
  knownBots: ReadonlySet<string>,
): boolean {
  return contact?.profile?.automated === true || knownBots.has(accountId);
}

/** The bots the member lists this session read name, kept current. */
export function useKnownBots(): ReadonlySet<string> {
  const lists = useStore(scopedSpaceQueryStore, useShallow((state) => selectMemberRows(state.entries)));
  return useMemo(() => botsOfLists(lists), [lists]);
}

/** The AI-operated bots the member lists this session read name, kept current. */
export function useKnownAiBots(): ReadonlySet<string> {
  const lists = useStore(scopedSpaceQueryStore, useShallow((state) => selectMemberRows(state.entries)));
  return useMemo(() => aiBotsOfLists(lists), [lists]);
}
