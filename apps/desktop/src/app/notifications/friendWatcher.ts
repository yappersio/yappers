// Friend requests and their acceptance (plan slice T5). Watches the canonical account snapshot: the
// first ready snapshot of the run is the baseline (requests waiting at start are the People
// entry's badge, not news), and each later one is compared with the one before
// (`friendChanges.ts`). A request that arrived and one of the reader's that was accepted are told
// with the friend's name; a request the reader accepts itself, here or on another device, is not.

import type { ContactSnapshot } from "../../bridge/backend";
import { contactDisplayName, knownMemberNames } from "../../features/people/personName";
import { inboxContactName } from "./inboxActor";
import { friendChanges } from "./friendChanges";
import { decideFriend } from "./notificationDecision";
import { friendAcceptedNotice, friendRequestNotice } from "./notificationText";
import { readReadyAccount } from "./readAccount";
import type { Watcher, WatcherContext } from "./watcherContext";

export function createFriendWatcher(context: WatcherContext): Watcher {
  const { deps } = context;

  return {
    start() {
      let previous: readonly ContactSnapshot[] | null = null;
      const look = () => {
        const contacts = readReadyAccount(deps.canonical, context.accountId)?.contacts ?? null;
        if (contacts === null || contacts === previous) return;
        const before = previous;
        previous = contacts;
        if (before === null) return;
        const changes = friendChanges(before, contacts);
        if (changes.requests.length === 0 && changes.accepted.length === 0) return;
        const names = knownMemberNames(deps.queryStore.getState().entries);
        const copy = deps.environment.copy();
        for (const contact of changes.requests) {
          context.deliver(
            decideFriend(context.preferences()),
            {
              ...friendRequestNotice(copy, contactDisplayName(contact, names)),
              target: { kind: "person", accountId: contact.accountId },
            },
            {
              id: `friend:${contact.accountId}:${contact.requestId}`,
              kind: "friendRequest",
              at: deps.environment.now(),
              actor: inboxContactName(contact, names),
              context: "",
              source: {
                type: "friend",
                peer: contact.accountId,
                requestId: contact.requestId ?? "",
              },
              ext: { actorId: contact.accountId },
            },
          );
        }
        for (const contact of changes.accepted) {
          context.deliver(
            decideFriend(context.preferences()),
            {
              ...friendAcceptedNotice(copy, contactDisplayName(contact, names)),
              target: { kind: "person", accountId: contact.accountId },
            },
            {
              id: `friend-accepted:${contact.accountId}:${contact.requestId}`,
              kind: "friendAccepted",
              at: deps.environment.now(),
              actor: inboxContactName(contact, names),
              context: "",
              source: {
                type: "status",
                key: `friend-accepted:${contact.accountId}`,
                route: "/people",
              },
              ext: { actorId: contact.accountId },
            },
          );
        }
      };
      look();
      return deps.canonical.subscribe(look);
    },
  };
}
