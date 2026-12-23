// "My Yapps" sessions as the list shows them (2026-12-06): where a session lives in words, which
// chat and message opening it goes to, and how pages and live refreshes combine. Pure: the host's
// pages go in, rows and routes come out.

import type { MyYappSession } from "../../bridge/myYappSessionsBridge";
import type { MessageCatalog } from "../../i18n/types";
import type { WebxdcChat } from "./webxdcStore";

type SessionCopy = Pick<
  MessageCatalog["webxdc"],
  "mySessionsWithPerson" | "mySessionsInChannel" | "mySessionsInGroup" | "mySessionsInRoom"
>;

/**
 * Where `session` lives: "with Serhan", "#general in Busy Lounge", "in Book club". `friend` names
 * a DM's peer as the app already names them; null when this device has no name for them yet.
 */
export function sessionWhere(session: MyYappSession, copy: SessionCopy, friend: string | null): string | null {
  const place = session.place;
  if (place.kind === "dm") return friend === null ? null : copy.mySessionsWithPerson(friend);
  if (place.channelName === null) return copy.mySessionsInGroup(place.spaceName);
  return place.appRoom
    ? copy.mySessionsInRoom(place.channelName, place.spaceName)
    : copy.mySessionsInChannel(place.channelName, place.spaceName);
}

/** The chat `session` lives in, in the shape the Yapp store and its route use. */
export function sessionChat(session: MyYappSession, friend: string | null): WebxdcChat {
  const place = session.place;
  if (place.kind === "dm") return { kind: "dm", peerAccountId: place.peerAccountId, name: friend ?? "" };
  return {
    kind: place.appRoom ? "room" : "channel",
    roomId: place.roomId,
    channelId: place.channelId,
    name: place.channelName ?? place.spaceName,
  };
}

/** The router state that scrolls the chat to the message carrying the Yapp, when it has one. */
export function sessionJumpState(session: MyYappSession): { jumpToDeliveryId?: string; jumpToOperationId?: string } {
  if (session.messageId === null) return {};
  return session.place.kind === "dm"
    ? { jumpToDeliveryId: session.messageId }
    : { jumpToOperationId: session.messageId };
}

/** The list after a page: the new rows follow the ones held, an instance never twice. */
export function appendSessions(held: readonly MyYappSession[], page: readonly MyYappSession[]): MyYappSession[] {
  const seen = new Set(held.map((session) => session.instance));
  return [...held, ...page.filter((session) => !seen.has(session.instance))];
}

/** How long a burst of Yapp updates waits before the list reads again. */
export const MY_SESSIONS_REFRESH_DEBOUNCE_MS = 400;
