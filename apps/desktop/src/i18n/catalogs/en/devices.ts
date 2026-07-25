import type { DeviceSnapshot } from "../../../bridge/backend";

export const deviceMessages = {
  title: "Devices",
  authorityEyebrow: "Account authority",
  routeDescription:
    "Inspect every device generation currently projected for this account.",
  account: "Account",
  adminState: "Admin controls",
  adminAvailable: "Available on this device",
  adminUnavailable: "Root seed required",
  localGeneration: "Local generation",
  fieldTitle: "Device field",
  fieldDescription: "A spatial view of the same canonical device ledger.",
  moreDevices: (count: number) => `+${count} more`,
  moreDeviceCount: (count: number) => `+${count}`,
  moreLabel: "more",
  showAllDevices: (count: number) => `Show all ${count} devices`,
  hideAllDevices: "Hide full device list",
  archiveTitle: "Revoked generations",
  ledgerTitle: "Device ledger",
  ledgerDescription:
    "Device generations ordered by local identity and exact backend state.",
  securityNotesTitle: "Authority notes",
  securityNotesDescription:
    "The root seed governs account authority. Device state reflects the current manifest; it does not report reachability, synchronization, operating system, or location.",
  rootSeedNote:
    "Root seed controls account authority and is never transferred during pairing.",
  pairingNote:
    "Pairing authorizes one exact device generation; readiness still requires backend catch-up.",
  revocationNote:
    "Revocation freezes the accepted generation head. It cannot erase information already held by that device.",
  emptyTitle: "Device projection unavailable",
  emptyDescription:
    "Hub did not project the local device in the current account snapshot.",
  activeCount: (count: number) => `${count} active`,
  inactiveCount: (count: number) => `${count} inactive`,
  conflictCount: (count: number) => `${count} need attention`,
  revokedCount: (count: number) => `${count} revoked`,
  openDetails: (name: string, generation: number) =>
    `Open ${name}, generation ${generation} details`,
  endpointAvailable: "Endpoint id available",
  endpointUnavailable: "No endpoint id projected",
  inspectorEyebrow: "Device detail",
  closeDetails: "Close device details",
  localMarker: "Local device generation",
  remoteMarker: "Account device generation",
  deviceId: "Device id",
  generationLabel: "Generation",
  endpoint: "Iroh endpoint id",
  endpointNotProjected: "Not projected",
  copyDeviceId: "Copy device id",
  copyEndpointId: "Copy endpoint id",
  copyManifestId: "Copy manifest id",
  manifestCopied: "Manifest id copied.",
  manifestCopyFailed: "Manifest id could not be copied.",
  technicalDetails: "Technical details",
  manifestId: "Current manifest id",
  governanceTitle: "Governance",
  localRevokeUnavailable:
    "This local device cannot revoke itself through the device action.",
  remoteGovernanceDescription:
    "Authority changes target this exact device id and generation.",
  removedTitle: "Device no longer projected",
  removedDescription:
    "The selected device generation is absent from the latest canonical snapshot.",
  detailHelp:
    "Device details come from the latest account snapshot and identify one exact device generation.",
  pairingAuthorityExplanation:
    "Approving this payload authorizes a new device generation. The root seed is not transferred, and the new device must finish catch-up before it becomes ready.",
  pairingApproved: "Device authorization started",
  pairingApprovedDetail: (shortDeviceId: string, generation: number) =>
    `Device ${shortDeviceId}, generation ${generation}, was authorized. Readiness still depends on backend catch-up and installation.`,
  adminSeedExplanation:
    "The seed unlocks root-admin capability on this device. It remains only in this mounted form and is cleared before submission.",
  revokeTitle: "Revoke device generation",
  exactDeviceGeneration: (shortDeviceId: string, generation: number) =>
    `Device ${shortDeviceId}, generation ${generation}`,
  strictFreezeExplanation:
    "Strict-freeze revocation freezes the exact last accepted chain head for this device generation.",
  strictFreezeFutureOperations:
    "Future operations from this generation will no longer be accepted.",
  strictFreezeRecipientSlots:
    "Future packet recipient slots will exclude this generation.",
  strictFreezeKnownPlaintext:
    "Information already possessed by this device cannot be made unknown.",
  strictFreezeUnseenOperations:
    "Unseen offline operations from this generation may be rejected.",
  confirmRevoke: "Revoke this generation",
  revokeCommittedTitle: "Device authority revoked",
  revokeCommitted: "The root-signed governance change committed.",
  revokeCommittedDegradedTitle: "Authority revoked; refresh needs attention",
  revokeCommittedDegraded:
    "The governance change committed, but some local view or network refresh work did not complete.",
  frozenSequence: "Frozen sequence",
  activeDevices: (count: number) => `${count} active devices`,
  pairDevice: "Pair device",
  manageWithSeed: "Manage with seed",
  localDevice: "This device",
  deviceName: (shortDeviceId: string) => `Device ${shortDeviceId}`,
  revokeAccess: "Revoke access",
  enableAdmin: "Enable administration",
  enableAdminSubtitle: "Enter this account's seed words",
  seedWords: "Seed words",
  pairNewDevice: "Pair new device",
  pairNewDeviceSubtitle: "Enter the pairing code shown on the new device",
  pairingCode: "Pairing code",
  pair: "Pair",
  adminEnabled: "Administration enabled on this device.",
  pairingStarted: (shortDeviceId: string, generation: number) =>
    `Device ${shortDeviceId}, generation ${generation}, authorized. Sync started.`,
  pairingStartedRefreshPending: (
    shortDeviceId: string,
    generation: number,
  ) =>
    `Device ${shortDeviceId}, generation ${generation}, authorized. Device list refresh is pending.`,
  revokeConfirmation: (name: string) =>
    `${name} will be permanently revoked. Unsynced changes from it will be rejected and cannot be recovered. Make sure your devices are synced. Continue?`,
  revoked: "Device revoked.",
  revokedLocalRefreshFailed:
    "Device revoked. The local view could not refresh; restart the app.",
  revokedNetworkRefreshFailed:
    "Device revoked. The change will propagate when the network reconnects.",
  status: (status: DeviceSnapshot["status"]): string => {
    switch (status) {
      case "active":
        return "Active";
      case "revoked":
        return "Revoked";
      case "conflict":
        return "Needs attention";
      case "inactive":
        return "Inactive";
    }
  },
  error: (code: string): string => {
    switch (code) {
      case "invalid_pairing_code":
        return "Pairing code is invalid.";
      case "pairing_code_too_long":
        return "Pairing code is too long.";
      case "pairing_unavailable":
        return "Connection is not ready for pairing.";
      case "pairing_approval_failed":
        return "Device could not be authorized.";
      case "device_admin_required":
        return "A device holding the seed is required.";
      case "device_admin_unavailable":
        return "The local seed vault could not be opened. Check the data directory and Windows session.";
      case "root_seed_mismatch":
        return "This seed belongs to another account.";
      case "invalid_seed_phrase":
        return "Seed words are invalid.";
      case "seed_input_too_long":
        return "Seed input is too long.";
      case "device_generation_not_active":
        return "This device generation is no longer active.";
      case "cannot_revoke_local_device":
        return "You cannot revoke the device you are currently using here.";
      case "pairing_response_target_mismatch":
      case "device_admin_response_target_mismatch":
      case "device_response_target_mismatch":
        return "The action completed for a different target and was not applied to this view.";
      default:
        return "Device action could not be completed.";
    }
  },
} as const;
