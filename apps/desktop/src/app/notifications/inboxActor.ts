import type { ContactSnapshot } from "../../bridge/backend";
import { contactKnownName } from "../../features/people/personName";
import type { InboxEvent } from "./inboxModel";

export interface ResolvedInboxActor {
  peer: string | undefined;
  name: string;
  /** No contact or member name is known; the row shows a neutral person glyph. */
  unknown?: boolean;
}

export function inboxActorPeer(item: InboxEvent): string | undefined {
  if ("peer" in item.source) return item.source.peer;
  return typeof item.ext.actorId === "string" ? item.ext.actorId : undefined;
}

/** Constant-time lookups against the owner-built indices; never scans members or contacts. */
export function resolveInboxActor(
  item: InboxEvent,
  contactsById: ReadonlyMap<string, ContactSnapshot>,
  memberNames: ReadonlyMap<string, string>,
): ResolvedInboxActor {
  const peer = inboxActorPeer(item);
  const contact = peer ? contactsById.get(peer) : undefined;
  const known = contact ? contactKnownName(contact, memberNames) : "";
  const member = peer ? memberNames.get(peer)?.trim() : "";
  return { peer, name: known || member || item.actor.trim() };
}
