export const feedbackMessages = {
  close: "Dismiss notification",
  diagnosticCode: (code: string) => `Diagnostic code: ${code}`,
  profileRefreshPending:
    "Profile saved. The local view has not refreshed yet.",
  deviceRefreshDegraded:
    "Device revoked. The durable change completed, but the local view has not refreshed.",
} as const;
