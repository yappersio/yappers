let prefill: { accountId: string; invite: string } | null = null;

export function setFriendRequestPrefill(
  accountId: string,
  invite: string,
): void {
  prefill = { accountId, invite };
}

export function readFriendRequestPrefill(accountId: string): string {
  return prefill?.accountId === accountId ? prefill.invite : "";
}

export function clearFriendRequestPrefill(accountId?: string): void {
  if (accountId === undefined || prefill?.accountId === accountId) {
    prefill = null;
  }
}
