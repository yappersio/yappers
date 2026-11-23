import { commandErrorMessage } from "../../commandErrors";
export function platformVaultErrorMessage(code: string): string | null {
  return code === "platform_vault_unavailable" || code === "platform_vault_access_failed"
    ? commandErrorMessage("en", code, "feedback.platformVaultErrorMessage") : null;
}

export const feedbackMessages = {
  close: "Dismiss notification",
  iosBackupProtectionFailedTitle: "Backup protection failed",
  iosBackupProtectionFailedDetail:
    "App data may end up in iCloud backups. Yappers retries at next start.",
  diagnosticCode: (code: string) => `Diagnostic code: ${code}`,
  profileRefreshPending:
    "Profile saved. The screen hasn't refreshed yet.",
  deviceRefreshDegraded:
    "Device revoked. The screen hasn't refreshed yet.",
  deviceRevokeCommittedDegraded:
    "Device revoked, but some screens or the network haven't updated yet.",
  openIntentRejected:
    "This link is invalid or not allowed here.",
} as const;
