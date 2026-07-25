export const feedbackMessages = {
  close: "Dismiss notification",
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
