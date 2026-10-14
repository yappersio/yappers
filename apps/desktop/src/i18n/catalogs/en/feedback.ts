import { commandErrorMessage } from "../../commandErrors";
export function platformVaultErrorMessage(code: string): string | null {
  return code === "platform_vault_unavailable" || code === "platform_vault_access_failed"
    ? commandErrorMessage("en", code, "feedback.platformVaultErrorMessage") : null;
}

export const feedbackMessages = {
  close: "Dismiss notification",
  iosBackupProtectionFailedTitle: "Device backup protection failed",
  iosBackupProtectionFailedDetail:
    "Yappers can continue, but its app data may be included in iCloud or device backups. Restore your account with your recovery words. Yappers will retry protection next time it starts.",
  diagnosticCode: (code: string) => `Diagnostic code: ${code}`,
  profileRefreshPending:
    "Profile saved. The local view has not refreshed yet.",
  deviceRefreshDegraded:
    "Device revoked. The durable change completed, but the local view has not refreshed.",
  deviceRevokeCommittedDegraded:
    "Device authority was revoked, but some local view or network refresh work needs attention.",
  openIntentRejected:
    "This open request is invalid, unavailable, or not allowed in the current account state.",
} as const;
