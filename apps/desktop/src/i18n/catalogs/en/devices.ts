import { commandErrorMessage } from "../../commandErrors";
import type { DeviceSnapshot } from "../../../bridge/backend";



export const deviceMessages = {
  thisDeviceRevokedShort: "Device revoked",
  thisDeviceRevoked: "This device was revoked",
  thisDeviceRevokedDetail: "This device can't connect anymore. Use your recovery words or another device to get back in.",
  setUpAgain: "Set up this device again",
  setUpAgainTitle: "Set up this device again?",
  setUpAgainDetail:
    "This device starts over at pairing or restoring from your words. The old data is kept aside on this computer, not deleted.",
  setUpAgainConfirm: "Set up again",
  title: "Devices",
  backToSettings: "Back to Settings",
  fieldTitle: "Device map",
  archiveTitle: "Removed devices",
  connectedTitle: "Connections",

  connectedRefresh: "Refresh",
  connectedLoading: "Loading connections…",
  connectedUpdating: "Updating connections…",
  connectedUnavailable: "Live connection details aren't available yet.",
  connectedUnavailableHint: "Try again when the network is ready.",
  orbitFailed: "Couldn’t display the device map.",
  connectedReadFailed: "Connection refresh failed",
  connectedRetryHint: "Try again to read the current connections.",
  connectedEmpty: "Not connected to anyone right now.",
  connectedPartial: "Some connections may be missing from this reading.",
  connectedCaptured: "Last read",
  connectedCount: (count: number, partial: boolean) => `${partial ? "At least " : ""}${count} connected`,
  connectedServersTitle: "Servers",
  connectedOtherTitle: "Other connections",
  connectedServerMailbox: "Mailbox",
  connectedServerPush: "Notification server",
  connectedServerMirror: (space: string) => `Space mirror: ${space}`,
  connectedServerMirrorGeneric: "Space mirror",
  connectedFriend: "Friend",
  connectedMember: "Space member",
  connectedBot: "Bot",
  connectedPairing: "Pairing",
  connectedFriendRequest: "Friend request",
  connectedJoinRequest: "Join request",
  connectedUnknown: "Unknown connection",
  connectedDirectLan: "Direct · same network",
  connectedDirectInternet: "Direct · internet",
  connectedRelayHost: (host: string) => `Relay · ${host}`,
  connectedSince: "Connected since",
  logDmReceived: "DM received",
  logDmSent: "DM sent",
  logReadReceipt: "Read receipt",
  logSpaceMessage: (space: string | null) => space === null ? "Space message" : `Space message · ${space}`,
  logMailboxFetch: "Mailbox fetched",
  connectedPath: (path: "direct" | "relayed" | "unknown") => path === "direct" ? "Direct" : path === "relayed" ? "Relayed" : "Path unknown",
  ledgerTitle: "Your devices",
  ledgerDescription: "This device first, then your other devices.",
  hideRemoved: "Hide removed devices",
  securityNotesTitle: "Security notes",
  rootSeedNote:
    "Your recovery words control your account. They are never sent to a device you pair.",
  pairingNote:
    "Adds a device to your account. It may take a moment to catch up.",
  revocationNote:
    "Revoking signs a device out. It can't erase what it already has.",
  emptyTitle: "This device isn't listed",
  emptyDescription:
    "Not in your device list yet. Try again in a moment.",
  unavailableTitle: "Devices aren't available yet",
  unavailableDescription:
    "Your account hasn't loaded its device list yet. Try again.",
  onlyThisDeviceTitle: "Just this device so far",
  onlyThisDeviceDescription:
    "Pair another device to use Yappers there too.",
  activeCount: (count: number) => `${count} signed in`,
  pendingCount: (count: number) => `${count} not paired`,
  inactiveCount: (count: number) => `${count} inactive`,
  conflictCount: (count: number) => `${count} need attention`,
  revokedCount: (count: number) => `${count} removed`,
  openDetails: (name: string) => `Open details for ${name}`,
  inspectorTitle: "Device details",
  closeDetails: "Close device details",
  connectionOnline: "Online",
  connectionChecking: "Checking connection",
  connectionOffline: "Offline",
  connectionUnknown: "Connection unknown",
  statusLabel: "Status",
  nameLabel: "Name",
  platformLabel: "Platform",
  addedLabel: "Added",
  lastSeenLabel: "Last seen",
  rename: "Rename",
  renameTitle: "Rename this device",
  renameDescription: "The name your other devices see for this one.",
  renameLabel: "Device name",
  renameReset: "Use computer name",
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
  endpoint: "Network id",
  endpointNotProjected: "Not available",
  copyDeviceId: "Copy device id",
  copyEndpointId: "Copy network id",
  copyManifestId: "Copy device list id",
  deviceIdCopied: "Device id copied.",
  deviceIdCopyFailed: "Device id could not be copied.",
  endpointIdCopied: "Network id copied.",
  endpointIdCopyFailed: "Network id could not be copied.",
  manifestCopied: "Device list id copied.",
  manifestCopyFailed: "Device list id could not be copied.",
  technicalDetails: "Technical details",
  manifestId: "Device list id",
  revokeExplanation:
    "Signs this device out. It can't read new messages or act for you.",
  revokeLocalNote:
    "You are using this device, so it can't be revoked from here.",
  revokedNote: "This device was signed out of your account.",
  revokeNeedsAdminNote:
    "To remove devices, enable administration on this device with your recovery words.",
  revokeUnavailableNote: "This device can't be revoked right now.",
  removedTitle: "Device not found",
  removedDescription:
    "This device is no longer in your account's device list.",
  detailHelp:
    "Shows one of your devices. Revoking it signs it out of your account.",
  comparisonTitle: "Check the words",
  comparisonApproverStep: "The new device shows four words. Continue only if they are the same.",
  comparisonApproverAccount: "Adding to",
  comparisonNoName: "No name set",
  comparisonMatch: "They match",
  comparisonMismatch: "They don't match",
  comparisonApproverConfirmed: "Waiting for the new device…",
  comparisonWhy: "Why words?",
  comparisonWhyBody:
    "Matching words mean your two devices are talking to each other, not to someone who copied your code. No words on the other device? Choose \"They don't match\".",
  pairingAuthorityExplanation:
    "The new device gets full access to your account.",
  pairingEnterCode: "Enter code instead",
  showCodeStep: "On your new device, choose \"Pair with another device\". A phone scans this QR; a computer types the short code.",
  shortCodeLabel: "Short code",
  longCodeToggle: "Show the long code",
  enterCodeInstead: "Enter a code instead",
  showCodeInstead: "Show a code instead",
  codeExpired: "This code expired.",
  newCode: "New code",
  keepCodePrivateBody:
    "Only scan it with your own device. Don't show it in a screen share or a photo.",
  reachingNewDevice: "Connecting…",
  comparisonApproverStepReverse:
    "Tap the four words your new device shows, then choose \"They match\".",
  comparisonWhyBodyReverse:
    "No words on your new device? Someone else used this code. Choose \"They don't match\".",
  pairingApproved: "Device approved",
  pairingApprovedDetail: "The device was added. It may take a moment to catch up.",
  adminSeedExplanation:
    "Lets this device manage your devices. The words are cleared once you submit.",
  revokeDevice: "Revoke device",
  revokeConfirmTitle: (name: string) => `Revoke ${name}?`,
  revokeConfirmDescription:
    "It can't read new messages or act for you. It keeps what it has.",
  cleanupLabel: "Also delete its recent messages everywhere",
  cleanupOff: "Off",
  cleanupWindow: (windowMs: number) =>
    windowMs === 3_600_000 ? "1 hour" : windowMs === 86_400_000 ? "24 hours" : "7 days",
  cleanupCounting: "Counting...",
  cleanupCount: (count: number) =>
    count === 0
      ? "Nothing will be deleted"
      : count === 1
        ? "1 message will be deleted"
        : `${count} messages will be deleted`,
  cleanupDone: (count: number) => (count === 1 ? "1 message deleted" : `${count} messages deleted`),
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
  otherDevice: (index: number | null) =>
    index === null ? "Another device" : `Another device ${index}`,
  enableAdmin: "Enable admin",
  enableAdminSubtitle: "Enter your account's recovery words",
  seedWords: "Recovery words",
  seedWordN: (index: number) => `Recovery word ${index}`,
  showSeedWords: "Show words",
  pairNewDevice: "Pair new device",

  pairingCode: "Pairing code",
  pairingCodeHint: "The new device's short code (XXXXX-XXXXX) or its long code.",
  pairingConnecting: "Connecting…",
  pairingCodeInvalid: "That isn't a pairing code. Copy the whole code from the new device.",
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
        return "Not paired";
      case "inactive":
        return "Inactive";
    }
  },
  removal: (removal: NonNullable<DeviceSnapshot["removal"]>): string => {
    switch (removal) {
      case "removing":
        return "Removing…";
      case "publishing":
        return "Finishing the removal…";
      case "failed":
        return "Removal didn't finish";
    }
  },
  retryRemoval: (count: number) => count === 1 ? "Retry removal" : `Retry ${count} removals`,
  removalTitle: "Device removals",
  // #32/#34: the restore step (the backup search, then the devices you no longer use) and the
  // unused-device strip.
  restore: {
    fetchUnlock: "Unlock to request a copy of your backup.",
    unlockToFetch: "Unlock and ask",
    askPending: "Your previous request is still finishing. Try again in a moment.",
    title: "Restoring your account",
    connectingDevice: (name: string) => `Connecting to your device ${name}…`,
    searching: "Finding your backup",
    searchingDetail:
      "Trusted friends hold an encrypted copy. This can take a few minutes.",
    found: "Backup found. Restoring…",
    needsUnlock: "Your backup was found. Unlock to restore it.",
    restore: "Restore",
    installed: "Friends and Spaces restored",
    installedDetail: (contacts: number, spaces: number, waiting: number, failed: number) =>
      `${contacts} friends restored, ${waiting} waiting for friends, ${failed} not verified; ${spaces} Spaces restored.`,
    continueWithoutBackup: "Skip backup",
    skipTitle: "Start without your backup?",
    skipDescription: "Your friends keep your old backup for now. Once you back up again, it replaces theirs.",
    continue: "Continue",
    reviewTitle: "Remove unused devices",
    reviewLead: "Until you remove them, these devices can still read your new messages.",
    lastSeen: (ago: string) => `Last seen ${ago}`,
    notSeen: "Not seen since the restore",
    removeSelected: (count: number) => `Remove selected (${count})`,
    keepAll: "Keep all",
    reviewDone: "Done",
    removeTitle: (count: number) => (count === 1 ? "Remove 1 device?" : `Remove ${count} devices?`),
    removeDescription: "They stop getting your messages. A device you still have can be paired again.",
    removed: (count: number) => (count === 1 ? "1 device removed" : `${count} devices removed`),
    removeIncomplete: "Some devices were not removed. Try again from Devices.",
    removeSkipped: (count: number) =>
      count === 1
        ? "1 selected device was not removed because it is no longer eligible."
        : `${count} selected devices were not removed because they are no longer eligible.`,
    confirmTitle: "Your backup was found",
    settingsOverwrite: "Finishing this restore may replace settings on this device with settings from the backup.",
    targetChanged: "This backup is no longer available to restore.",
    searchFailed: "The backup search could not finish.",
    confirmBody: (holder: string | null) =>
      `${holder ?? "A trusted friend"} keeps a copy of your backup. Restore it?`,
    confirmMade: "Made",
    confirmFound: "Found",
    confirmHolds: "Holds",
    holds: (contacts: number, spaces: number) => `${contacts} friends, ${spaces} Spaces`,
    notNow: "Not now",
    // RT-12: a found copy older than a backup the restore learned of.
    olderCopy: (newer: string) =>
      `A newer backup of this account exists (version ${newer}). This copy is older: installing it brings back an earlier state.`,
    // RT-2: the holders that answered the restore as friends, before any friend request.
    answered: {
      title: "These people answered as your friends",
      lead: "Check the people you want back as friends. Only they get a friend request; the rest get nothing.",
      send: "Send friend requests",
    },
    unused: (count: number) =>
      count === 1
        ? "1 device hasn't been seen for a while and can still read new messages."
        : `${count} devices haven't been seen for a while and can still read new messages.`,
    unusedWhere: "Remove it on a device with your recovery words.",
    review: "Review",
    stillUse: (count: number) => (count === 1 ? "I still use it" : "I still use them"),
    platform: { windows: "Windows", macos: "macOS", linux: "Linux", android: "Android", ios: "iOS" } as Record<string, string>,
    askFriend: "Ask a friend",
    ask: {
      title: "Restore from a friend",
      lead: "Ask a trusted friend who keeps your backup: enter their friend code or pick them.",
      codeLabel: "Friend code",
      friendsLabel: "Your friends",
      send: "Ask",
      connecting: (name: string | null) => (name === null ? "Connecting to your friend…" : `Connecting to ${name}…`),
      found: (name: string | null) => (name === null ? "Your backup was found" : `${name} has your backup`),
      restoring: "Restoring your friends and Spaces…",
      back: (contacts: number, spaces: number) => `${contacts} friends, ${spaces} Spaces are back.`,
      reason: {
        incomplete: "Some records couldn’t be restored yet. We kept the encrypted copy. Try again after your devices sync.",
        no_copy: "This friend doesn't keep your backup. Try another friend.",
        unreachable: "Couldn't reach this friend. Ask them to open Yappers, then try again.",
        invalid_code: "That code didn't work. Check it, or try another friend.",
        needs_unlock: "Your backup was found. Unlock to restore it.",
      } as Record<string, string>,
      settingsEntry: "Get my backup",
      // Owner request 2026-11-06: a friend's copy on a working device adds only what is missing.
      merge: {
        title: "Add what's missing?",
        description: "Only what this device lacks comes from the backup, and nothing here is removed. Friends you removed and Spaces you left since then stay that way.",
        confirm: "Add missing",
        keptBy: "Kept by",
        friends: "Friends",
        spaces: "Spaces",
        settings: "Settings",
        nothingTitle: "Nothing new in this backup",
        nothingDetail: "This device already has everything in it.",
        added: (friends: number, spaces: number, settings: number) => {
          const parts = [
            friends > 0 ? `${friends} ${friends === 1 ? "friend" : "friends"}` : null,
            spaces > 0 ? `${spaces} ${spaces === 1 ? "Space" : "Spaces"}` : null,
            settings > 0 ? `${settings} ${settings === 1 ? "setting" : "settings"}` : null,
          ].filter((part) => part !== null);
          return parts.length === 0 ? "Backup merged" : `Added ${parts.join(", ")}`;
        },
      },
      summary: {
        searching: "Still looking with your friends",
        restoring: "Restoring…",
        waiting: "Found, waiting for you",
        restored: "Restored",
        not_found: "Not found yet",
      },
    },
  },
  orbitLabel: "Connection orbit: this device in the centre, each connection on its own orbit",
  orbitRelayVia: (host: string) => `Relay · ${host}`,
  orbitDirect: "Direct",
  orbitOffline: "Offline",
  orbitRtt: (ms: number) => `${ms < 1 ? "<1" : ms} ms`,
  orbitGate: (host: string) => `Relay server · ${host}`,
  networkThisDevice: "This device",
  networkDevice: "Device",
  networkHomeRelay: "Home relay",
  networkPrivacy: "Private mode",
  networkPrivacyState: (on: boolean) => on ? "On" : "Off",
  networkLinks: "Links",
  networkLinksValue: (direct: number, relayed: number) => `${direct} direct · ${relayed} relayed`,
  activityTitle: "Activity",
  mapInfoLabel: "About the device map",
  hudYou: "You",
  hudAbstract: "Places abstract · no IP",
  legendDirect: "Direct",
  legendRelay: "Through a relay",
  logTyping: "typing",
  error: (code: string): string => commandErrorMessage("en", code, "devices.error"),
} as const;
