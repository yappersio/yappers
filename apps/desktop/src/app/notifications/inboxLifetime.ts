export interface InboxLifetime {
  accountId: string;
  deviceId: string;
  deviceGeneration: number;
}
export const inboxLifetimeKey = (identity: InboxLifetime) =>
  `${identity.accountId}:${identity.deviceId}:${identity.deviceGeneration}`;
/** Used by the existing snapshot lifecycle hook; loading snapshots never call this. */
export function createInboxLifetimeGuard(discard: (account?: string) => void) {
  let previous: InboxLifetime | null = null;
  let endedKey: string | null = null;
  return (next: InboxLifetime | null, endedAccount?: string) => {
    const old = previous;
    previous = next;
    if (next) {
      endedKey = null;
      if (old && inboxLifetimeKey(old) !== inboxLifetimeKey(next)) discard(old.accountId);
      return;
    }
    const key = endedAccount ?? "all";
    if (old || key !== endedKey) discard(old?.accountId ?? endedAccount);
    endedKey = key;
  };
}
