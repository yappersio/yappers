export const appMessages = {
  refreshStatus: "Refresh status",
  backupOpening: "Opening backup",
  appOpening: "Opening Yappers",
  localDataUnavailable: "Local data could not be read.",
  schemaResetRequired:
    "Another Yappers version wrote this data. Starting fresh keeps it in a renamed folder.",
  backendUnavailable: "Backend is not responding.",
  diagnosticCode: (code: string) => `Diagnostic code: ${code}`,
  contentStorageDegraded: "Content storage needs maintenance.",
  pairing: "Pairing",
  networkServiceRunning: "Network service running",
  networkServiceStarting: "Network service starting",
  networkWaitingForAccount: "Network waiting for an account",
  networkNotConfigured: "Network not configured",
  networkServiceError: "Network service error",
  networkServiceStopped: "Network service stopped",
  peerPresenceNotInferred: "Peer presence is not inferred",
  durableOutboxPreserved: "Durable outbox is preserved locally",
  utilityHelp: "Utility help",
  closeUtilityHelp: "Close utility help",
  activityInspectorHelp:
    "Network Activity shows local packet and provider records. A running network does not prove a peer is online or a delivery is complete.",
} as const;
