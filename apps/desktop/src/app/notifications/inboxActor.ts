import type { ContactSnapshot } from "../../bridge/backend";
import type { InboxEvent } from "./inboxModel";

/** Notification copy never uses the short-id fallback used by directory views. */
export function inboxActorName(value: string | null | undefined): string {
  const name = value?.trim() ?? "";
  return /^(?:[a-f\d]{64}|[a-f\d]{4,}[.…]{1,3}[a-f\d]{4,})$/i.test(name) ? "" : name;
}

export function inboxContactName(
  contact: ContactSnapshot,
  members: ReadonlyMap<string, string>,
): string {
  const own = inboxActorName(contact.profile?.displayName);
  const member = inboxActorName(members.get(contact.accountId));
  return contact.state === "accepted" ? own || member : member || own;
}

export function inboxActorPeer(item: InboxEvent): string | undefined {
  if ("peer" in item.source) return item.source.peer;
  if (typeof item.ext.actorId === "string") return item.ext.actorId;
  // Older accepted events stored only a status source. Recover identity for live names/avatars.
  if (item.kind === "friendAccepted") return /^friend-accepted:([^:]+)/.exec(item.id)?.[1];
  return undefined;
}
