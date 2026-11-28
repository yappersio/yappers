// The first-run facts and hints (owner 2026-11-27): whether the dock's
// create-Space tile and the People entry pulse, and the small benefit-first
// card each shows on hover or keyboard focus. The flags are this device's
// own; the pulses stop on the first press or as soon as their condition is
// false, and never pulse anything else.

import { useEffect } from "react";

import type { ContactSnapshot } from "../../../bridge/backend";
import { useCanonicalStore } from "../../../state/canonical/canonicalStore";
import { useI18n } from "../../../i18n/I18nProvider";
import { SCOPED_SPACE_LIST_KEY } from "../../scopedSpaces/scopedSpaceQueryRuntime";
import { useScopedSpaceQuery } from "../../scopedSpaces/scopedSpaceQueryStore";
import {
  shouldPulseFriends,
  shouldPulseSpaces,
  shouldStopFriendsPulse,
  shouldStopSpacesPulse,
} from "./firstRunModel";
import { useFirstRunPreferences } from "./firstRunPreferences";

const NO_CONTACTS: readonly ContactSnapshot[] = [];

export interface FirstRunFacts {
  listReady: boolean;
  spaceCount: number;
  friendCount: number;
}

/** The Space and friend counts the first-run hints read, live. */
export function useFirstRunFacts(accountId: string): FirstRunFacts {
  const entry = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const contacts = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts
      : NO_CONTACTS,
  );
  const listReady = entry != null &&
    entry.status !== "idle" && entry.status !== "loading" && entry.status !== "error";
  const spaceCount = entry?.kind === "spaceList"
    ? entry.spaces.length + entry.syncing.length + (entry.directoryOverflow ?? 0)
    : 0;
  const friendCount = contacts.filter((contact) => contact.state === "accepted").length;
  return { listReady, spaceCount, friendCount };
}

export type FirstRunHintKind = "spaces" | "friends";

/** Whether `kind`'s dock hint should pulse now; its first press or a false condition stops it for good. */
export function useFirstRunPulse(kind: FirstRunHintKind, accountId: string): boolean {
  const facts = useFirstRunFacts(accountId);
  const stopped = useFirstRunPreferences((state) =>
    kind === "spaces" ? state.preferences.spacesPulseStopped : state.preferences.friendsPulseStopped);
  const stopSpaces = useFirstRunPreferences((state) => state.stopSpacesPulse);
  const stopFriends = useFirstRunPreferences((state) => state.stopFriendsPulse);

  useEffect(() => {
    if (kind === "spaces" && shouldStopSpacesPulse(facts) && !stopped) stopSpaces();
    if (kind === "friends" && shouldStopFriendsPulse(facts) && !stopped) stopFriends();
  }, [facts, kind, stopped, stopFriends, stopSpaces]);

  return kind === "spaces"
    ? shouldPulseSpaces({ listReady: facts.listReady, spaceCount: facts.spaceCount, stopped })
    : shouldPulseFriends({ friendCount: facts.friendCount, stopped });
}

/** The words of one hint, from the active catalog. */
export function useFirstRunHintText(kind: FirstRunHintKind): { title: string; line: string } {
  const { messages } = useI18n();
  return kind === "spaces"
    ? { title: messages.firstSpace.pulseSpacesTitle, line: messages.firstSpace.pulseSpacesLine }
    : { title: messages.firstSpace.pulseFriendsTitle, line: messages.firstSpace.pulseFriendsLine };
}

/** The canonical contacts, for a shell that needs the accepted-friend count. */
export function useAcceptedFriendCount(): number {
  return useCanonicalStore((state) => {
    if (state.loadState.kind !== "ready" || state.loadState.snapshot.account.state !== "ready") return 0;
    return state.loadState.snapshot.account.contacts.filter((contact) => contact.state === "accepted").length;
  });
}
