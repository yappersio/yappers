// What changed between two account snapshots that a friend cares about (plan slice T5). Pure: the
// contacts before and after go in; the friend requests that arrived and the reader's requests that
// were accepted come out.
//   - A request arrived: a contact now pending that the reader can accept (an incoming request),
//     which was not one before.
//   - A request was accepted: a contact now accepted that was pending and not acceptable before,
//     which is the reader's own outgoing request. A request the reader (or another device of the
//     account) accepts was acceptable before, so it is never told back.

import type { ContactSnapshot } from "../../bridge/backend";

export interface FriendChanges {
  requests: ContactSnapshot[];
  accepted: ContactSnapshot[];
}

export function friendChanges(
  previous: readonly ContactSnapshot[],
  next: readonly ContactSnapshot[],
): FriendChanges {
  const before = new Map(previous.map((contact) => [contact.accountId, contact]));
  const incoming = (contact: ContactSnapshot | undefined) =>
    contact !== undefined && contact.state === "pending" && contact.canAccept;
  const requests: ContactSnapshot[] = [];
  const accepted: ContactSnapshot[] = [];
  for (const contact of next) {
    const was = before.get(contact.accountId);
    if (incoming(contact) && !incoming(was)) requests.push(contact);
    else if (
      contact.state === "accepted" &&
      was !== undefined &&
      was.state === "pending" &&
      !was.canAccept
    ) {
      accepted.push(contact);
    }
  }
  return { requests, accepted };
}
