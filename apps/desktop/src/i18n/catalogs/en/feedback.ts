export function platformVaultErrorMessage(code: string): string | null {
  switch (code) {
    case "platform_vault_unavailable":
      return "The operating-system key vault is unavailable. Unlock your OS session or credential store, then try again.";
    case "platform_vault_access_failed":
      return "The operating-system key vault could not be accessed. Unlock your OS session or credential store, then try again.";
    default:
      return null;
  }
}

export const feedbackMessages = {
  close: "Dismiss notification",
  startupStoreConflictTitle: "Yappers data was found in two locations.",
  startupStoreConflictDetail: (chosen: string, legacy: string) =>
    `Using ${chosen}. ${legacy} was left unchanged.`,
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
