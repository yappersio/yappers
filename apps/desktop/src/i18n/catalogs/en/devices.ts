import { commandErrorMessage } from "../../commandErrors";
import type { DeviceSnapshot } from "../../../bridge/backend";



export const deviceMessages = {
  thisDeviceRevokedShort: "Device revoked",
  thisDeviceRevoked: "This device was revoked",
  thisDeviceRevokedDetail: "This device no longer has permission to connect or make calls. Your local account data remains here; use another authorized device or your recovery words to recover access.",
  title: "Devices",
  adminState: "Admin access",
  fieldTitle: "Device map",
  fieldDescription: "A map of your devices.",
  archiveTitle: "Removed devices",
  connectedTitle: "Connected peers",
  connectedDescription: "Live connections held by this device right now.",
  connectedRefresh: "Refresh connections",
  connectedLoading: "Loading connections…",
  connectedUpdating: "Updating connections…",
  connectedUnavailable: "Live connection details aren't available yet.",
  connectedUnavailableHint: "Try again when the local network service is ready.",
  connectedReadFailed: "Connections could not be refreshed",
  connectedRetryHint: "Try again to read the current connections.",
  connectedEmpty: "This device holds no live peer connection right now.",
  connectedPartial: "Some connections may be missing from this reading.",
  connectedCaptured: "Last read",
  connectedCount: (count: number, partial: boolean) => `${partial ? "At least " : ""}${count} connected peer${count === 1 ? "" : "s"}`,
  connectedUnknownPeer: (prefix: string) => `Peer ${prefix}`,
  connectedPath: (path: "direct" | "relayed" | "unknown") => path === "direct" ? "Direct" : path === "relayed" ? "Relayed" : "Path unknown",
  connectedHeldPath: (path: string) => `Connected · ${path}`,
  connectedConnections: (count: number) => `${count} connection${count === 1 ? "" : "s"}`,
  connectedRtt: (ms: number) => `Shortest round trip: ${ms < 1 ? "<1" : ms} ms`,
  ledgerTitle: "Your devices",
  ledgerDescription: "This device first, then your other devices.",
  deviceCap: (active: number, limit: number) => `${active} of ${limit} devices`,
  securityNotesTitle: "Security notes",
  rootSeedNote:
    "Your recovery words control your account. They are never sent to a device you pair.",
  pairingNote:
    "Pairing adds one device to your account. It may need a moment to catch up before it is ready.",
  revocationNote:
    "Revoking a device signs it out of your account. It can't erase what that device already has.",
  emptyTitle: "This device isn't listed",
  emptyDescription:
    "Your account's device list doesn't include this device. Try again in a moment.",
  unavailableTitle: "Devices aren't available yet",
  unavailableDescription:
    "Your account hasn't loaded its device list yet. Try again.",
  onlyThisDeviceTitle: "Just this device so far",
  onlyThisDeviceDescription:
    "Pair another device to sync Yappers across more of your computers.",
  activeCount: (count: number) => `${count} signed in`,
  pendingCount: (count: number) => `${count} pairing not finished`,
  inactiveCount: (count: number) => `${count} inactive`,
  conflictCount: (count: number) => `${count} need attention`,
  revokedCount: (count: number) => `${count} removed`,
  openDetails: (name: string) => `Open details for ${name}`,
  inspectorTitle: "Device details",
  closeDetails: "Close device details",
  connectionOnline: "Online",
  connectionOffline: "Offline",
  connectionUnknown: "Connection unknown",
  statusLabel: "Status",
  nameLabel: "Name",
  platformLabel: "Platform",
  addedLabel: "Added",
  platform: (platform: string): string => {
    switch (platform) {
      case "windows":
        return "Windows";
      case "macos":
        return "macOS";
      case "linux":
        return "Linux";
      case "android":
        return "Android";
      case "ios":
        return "iOS";
      default:
        return platform;
    }
  },
  deviceId: "Device id",
  keyVersion: "Key version",
  endpoint: "Endpoint id",
  endpointNotProjected: "Not available",
  copyDeviceId: "Copy device id",
  copyEndpointId: "Copy endpoint id",
  copyManifestId: "Copy manifest id",
  deviceIdCopied: "Device id copied.",
  deviceIdCopyFailed: "Device id could not be copied.",
  endpointIdCopied: "Endpoint id copied.",
  endpointIdCopyFailed: "Endpoint id could not be copied.",
  manifestCopied: "Manifest id copied.",
  manifestCopyFailed: "Manifest id could not be copied.",
  technicalDetails: "Technical details",
  manifestId: "Current manifest id",
  revokeExplanation:
    "Revoking signs this device out of your account. It can no longer read new messages or act for you.",
  revokeLocalNote:
    "You are using this device, so it can't be revoked from here.",
  revokedNote: "This device was signed out of your account.",
  revokeNeedsAdminNote:
    "To revoke devices, first enable administration on this device.",
  revokeUnavailableNote: "This device can't be revoked right now.",
  removedTitle: "Device not found",
  removedDescription:
    "This device is no longer in your account's device list.",
  detailHelp:
    "Shows one of your devices. Revoking it signs it out of your account.",
  pairingAuthorityExplanation:
    "Approving adds the new device to your account. Your recovery words are not sent to it, and it may need a moment to catch up before it is ready.",
  pairingApproved: "Device approved",
  pairingApprovedDetail: (shortDeviceId: string) =>
    `Device ${shortDeviceId} was added to your account. It may need a moment to catch up before it is ready.`,
  adminSeedExplanation:
    "Your recovery words let this device manage your account's devices. They stay in this form only and are cleared as soon as you submit.",
  revokeDevice: "Revoke device",
  revokeConfirmTitle: (name: string) => `Revoke ${name}?`,
  revokeConfirmDescription:
    "It will be signed out of your account and can no longer read new messages or act for you. It keeps anything it already has.",
  revoked: "Device revoked",
  neverConnectedNote: "This device never finished pairing.",
  removeDevice: "Remove",
  removeConfirmTitle: (name: string) => `Remove ${name}?`,
  removeConfirmDescription: "It never finished pairing. It will be removed from your account.",
  removeDone: "Device removed",
  revokeCommittedDegraded:
    "The device was revoked, but some views may take a moment to update.",
  pairDevice: "Pair device",
  localDevice: "This device",
  deviceName: (shortDeviceId: string) => `Device ${shortDeviceId}`,
  enableAdmin: "Enable administration",
  enableAdminSubtitle: "Enter your account's recovery words",
  seedWords: "Recovery words",
  seedWordN: (index: number) => `Recovery word ${index}`,
  showSeedWords: "Show words",
  pairNewDevice: "Pair new device",
  pairNewDeviceSubtitle: "Enter the pairing code shown on the new device",
  pairingCode: "Pairing code",
  pair: "Pair",
  status: (status: DeviceSnapshot["status"]): string => {
    switch (status) {
      case "active":
        return "Signed in";
      case "revoked":
        return "Removed";
      case "conflict":
        return "Needs attention";
      case "pending":
        return "Pairing not finished";
      case "inactive":
        return "Inactive";
    }
  },
  // #32/#34: the restore step (the backup search, then the devices you no longer use) and the
  // unused-device strip.
  restore: {
    title: "Restoring your account",
    searching: "Looking for your backup with trusted friends",
    searchingDetail:
      "Your trusted friends keep an encrypted copy of your friends, Spaces and settings. This can take a few minutes; it keeps looking if you go on.",
    found: "Backup found. Restoring…",
    needsUnlock: "Your backup was found. Unlock to restore it.",
    restore: "Restore",
    installed: "Your friends and Spaces are back",
    installedDetail: (contacts: number, spaces: number) =>
      `${contacts === 1 ? "1 friend" : `${contacts} friends`} and ${spaces === 1 ? "1 Space" : `${spaces} Spaces`} were restored.`,
    continueWithoutBackup: "Continue without backup",
    continue: "Continue",
    reviewTitle: "Remove devices you no longer use",
    reviewLead: "Until you remove them, these devices can still read your new messages.",
    lastSeen: (ago: string) => `Last seen ${ago}`,
    notSeen: "Not seen since the restore",
    removeSelected: (count: number) => `Remove selected (${count})`,
    keepAll: "Keep all",
    removeTitle: (count: number) => (count === 1 ? "Remove 1 device?" : `Remove ${count} devices?`),
    removeDescription: "They stop getting your messages. A device you still have can be paired again.",
    removed: (count: number) => (count === 1 ? "1 device removed" : `${count} devices removed`),
    removeIncomplete: "Some devices were not removed. Try again from Devices.",
    confirmTitle: "Your backup was found",
    confirmBody: (holder: string, date: string) => `Your backup was found at ${holder} (${date}). Restore it?`,
    notNow: "Not now",
    unused: (count: number) =>
      count === 1
        ? "1 device has not been seen for a while. Until you remove it, it can still read new messages."
        : `${count} devices have not been seen for a while. Until you remove them, they can still read new messages.`,
    unusedWhere: "Remove it on a device with your recovery words.",
    review: "Review",
    stillUse: (count: number) => (count === 1 ? "I still use it" : "I still use them"),
    platform: { windows: "Windows", macos: "macOS", linux: "Linux", android: "Android", ios: "iOS" } as Record<string, string>,
  },
  error: (code: string): string => commandErrorMessage("en", code, "devices.error"),
} as const;
