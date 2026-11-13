// Friend requests and their acceptance (plan slice T5). Watches the canonical account snapshot: the
// first ready snapshot of the run is the baseline (requests waiting at start are the People
// entry's badge, not news), and each later one is compared with the one before
// (`friendChanges.ts`). A request that arrived and one of the reader's that was accepted are told
// with the friend's name; a request the reader accepts itself, here or on another device, is not.
//
// Requests that arrive together, or within a short window, become one notice with their count
// ("3 people want to be your friends"); each still gets its own inbox row, so People's list and the
// bell stay actionable. One request reads exactly as it always did.

import type { ContactSnapshot } from "../../bridge/backend";
import { contactKnownName, knownMemberNames } from "../../features/people/personName";
import { friendChanges } from "./friendChanges";
import { decideFriend } from "./notificationDecision";
import { friendAcceptedNotice, friendRequestNotice, friendRequestsNotice } from "./notificationText";
import { readReadyAccount } from "./readAccount";
import type { Watcher, WatcherContext } from "./watcherContext";

/** Requests closer together than this are told as one notice; each keeps its own inbox row. */
export const FRIEND_REQUEST_COALESCE_MS = 700;

export function createFriendWatcher(context: WatcherContext): Watcher {
  const { deps } = context;

  return {
    start() {
      let previous: readonly ContactSnapshot[] | null = null;
      let pendingRequests: ContactSnapshot[] = [];
      let requestTimer: ReturnType<typeof setTimeout> | null = null;

      const requestEvent = (contact: ContactSnapshot, names: ReadonlyMap<string, string>) => ({
        id: `friend:${contact.accountId}:${contact.requestId}`,
        kind: "friendRequest" as const,
        at: deps.environment.now(),
        actor: contactKnownName(contact, names),
        context: "",
        source: {
          type: "friend" as const,
          peer: contact.accountId,
          requestId: contact.requestId ?? "",
        },
        ext: { actorId: contact.accountId },
      });

      const deliverRequests = () => {
        requestTimer = null;
        if (!context.active() || pendingRequests.length === 0) {
          pendingRequests = [];
          return;
        }
        const requests = pendingRequests;
        pendingRequests = [];
        const names = knownMemberNames(deps.queryStore.getState().entries);
        const copy = deps.environment.copy();
        if (requests.length === 1) {
          const contact = requests[0];
          context.deliver(
            decideFriend(context.preferences()),
            {
              ...friendRequestNotice(copy, contactKnownName(contact, names) || copy.unknownActor),
              target: { kind: "person", accountId: contact.accountId },
            },
            requestEvent(contact, names),
          );
          return;
        }
        // One notice for the burst, but every request keeps its own bell row.
        for (const contact of requests) context.deliver(null, null, requestEvent(contact, names));
        context.deliver(
          decideFriend(context.preferences()),
          friendRequestsNotice(copy, String(requests.length)),
        );
      };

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
        if (changes.requests.length > 0) {
          pendingRequests.push(...changes.requests);
          if (requestTimer === null) {
            requestTimer = setTimeout(deliverRequests, FRIEND_REQUEST_COALESCE_MS);
          }
        }
        for (const contact of changes.accepted) {
          context.deliver(
            decideFriend(context.preferences()),
            {
              ...friendAcceptedNotice(copy, contactKnownName(contact, names) || copy.unknownActor),
              target: { kind: "person", accountId: contact.accountId },
            },
            {
              id: `friend-accepted:${contact.accountId}:${contact.requestId}`,
              kind: "friendAccepted",
              at: deps.environment.now(),
              actor: contactKnownName(contact, names),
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
      const unsubscribe = deps.canonical.subscribe(look);
      return () => {
        unsubscribe();
        if (requestTimer !== null) clearTimeout(requestTimer);
        requestTimer = null;
        pendingRequests = [];
      };
    },
  };
}
