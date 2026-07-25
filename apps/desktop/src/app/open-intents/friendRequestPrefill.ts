let prefill: { accountId: string; code: string } | null = null;

export function setFriendRequestPrefill(
  accountId: string,
  code: string,
): void {
  prefill = { accountId, code };
}

export function readFriendRequestPrefill(accountId: string): string {
  return prefill?.accountId === accountId ? prefill.code : "";
}

export function clearFriendRequestPrefill(accountId?: string): void {
  if (accountId === undefined || prefill?.accountId === accountId) {
    prefill = null;
  }
}
