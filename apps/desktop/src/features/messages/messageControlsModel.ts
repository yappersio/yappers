import type {
  AppSnapshot,
  ContactSnapshot,
} from "../../bridge/backend";

export interface ConversationProfileProjection {
  accountId: string;
  displayName: string | null;
  about: string | null;
  status: string | null;
  relationship: ContactSnapshot["state"];
}

export function projectConversationProfile(
  contact: ContactSnapshot,
): ConversationProfileProjection {
  return {
    accountId: contact.accountId,
    displayName: contact.profile?.displayName ?? null,
    about: contact.profile?.about ?? null,
    status: contact.profile?.status ?? null,
    relationship: contact.state,
  };
}

export function blockSnapshotMatchesTarget(
  snapshot: AppSnapshot,
  accountId: string,
  peerAccountId: string,
): boolean {
  if (
    snapshot.account.state !== "ready" ||
    snapshot.account.accountId !== accountId
  ) {
    return false;
  }
  return snapshot.account.contacts.some(
    (contact) =>
      contact.accountId === peerAccountId && contact.state === "blocked",
  );
}
