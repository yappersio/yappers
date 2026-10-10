export const appMessages = {
  refreshStatus: "Refresh status",
  backupOpening: "Opening backup",
  appOpening: "Opening Yappers",
  localDataUnavailable: "Local data could not be read.",
  schemaResetRequired:
    "This version cannot open your local data format. Your account and files have been kept. Quit Yappers and use a compatible version, or back up your data before explicitly resetting development data.",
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
