import type { ContactSnapshot } from "../../bridge/backend";

export type PeopleCollection = "accepted" | "pending" | "ignored" | "blocked";

/** The backend grants canAccept only for an incoming request still awaiting this person's answer. */
export function countIncomingFriendRequests(contacts: readonly ContactSnapshot[]): number {
  return contacts.filter((contact) => contact.state === "pending" && contact.canAccept).length;
}

export interface PeopleLibraryGroups {
  accepted: ContactSnapshot[];
  pending: ContactSnapshot[];
  ignored: ContactSnapshot[];
  blocked: ContactSnapshot[];
  duplicateNameAccountIds: Set<string>;
  queryActive: boolean;
}

export function buildPeopleLibrary(
  contacts: readonly ContactSnapshot[],
  query: string,
): PeopleLibraryGroups {
  const normalizedQuery = normalize(query);
  const queryActive = normalizedQuery.length > 0;
  const duplicateNameAccountIds = findDuplicateNameAccountIds(contacts);
  const visible = queryActive
    ? contacts.filter(
        (contact) =>
          (contact.state === "accepted" || contact.state === "pending" || contact.state === "restoring") &&
          matchesQuery(contact, normalizedQuery),
      )
    : [...contacts];

  return {
    accepted: visible.filter((contact) => contact.state === "accepted"),
    pending: visible.filter((contact) => contact.state === "pending" || contact.state === "restoring"),
    ignored: queryActive
      ? []
      : visible.filter((contact) => contact.state === "ignored"),
    blocked: queryActive
      ? []
      : visible.filter((contact) => contact.state === "blocked"),
    duplicateNameAccountIds,
    queryActive,
  };
}

function matchesQuery(
  contact: ContactSnapshot,
  normalizedQuery: string,
): boolean {
  const values: Array<string | null | undefined> = [
    contact.accountId,
    contact.profile?.displayName,
  ];
  if (contact.state === "accepted") {
    values.push(contact.profile?.about, contact.profile?.status);
  }
  return values.some(
    (value) => value !== null && value !== undefined && normalize(value).includes(normalizedQuery),
  );
}

function findDuplicateNameAccountIds(
  contacts: readonly ContactSnapshot[],
): Set<string> {
  const byName = new Map<string, string[]>();
  for (const contact of contacts) {
    const displayName = contact.profile?.displayName;
    if (displayName === undefined) continue;
    const key = normalize(displayName);
    const accountIds = byName.get(key) ?? [];
    accountIds.push(contact.accountId);
    byName.set(key, accountIds);
  }
  return new Set(
    [...byName.values()]
      .filter((accountIds) => accountIds.length > 1)
      .flat(),
  );
}

function normalize(value: string): string {
  return value.trim().toLocaleLowerCase("en-US");
}
