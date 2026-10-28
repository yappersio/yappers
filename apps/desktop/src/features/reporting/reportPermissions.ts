export const REPORT_PERMISSIONS = ["delete_others_messages", "kick", "ban"] as const;
export function mayReadReports(permissions: readonly string[]): boolean {
  return REPORT_PERMISSIONS.some((p) => permissions.includes(p));
}
