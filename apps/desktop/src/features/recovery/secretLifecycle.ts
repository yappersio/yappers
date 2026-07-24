export function retainsAccountSecret(
  ownerAccountId: string | null,
  activeAccountId: string | null,
): boolean {
  return ownerAccountId !== null && ownerAccountId === activeAccountId;
}
