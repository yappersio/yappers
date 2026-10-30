/** Short-lived receipts for local commands; unrelated changes remain visible. */
const ownChanges = new Map<string, number>();
export function suppressInboxChange(key: string): void {
  ownChanges.set(key, Date.now() + 30_000);
  for (const [held, expires] of ownChanges) if (expires < Date.now()) ownChanges.delete(held);
}
export const inboxChangeSuppressed = (key: string) => (ownChanges.get(key) ?? 0) > Date.now();
