import { commandErrorMessage } from "../../commandErrors";
import type { PairingFailure } from "../../../bridge/backend";


export const onboardingMessages = {
  refreshPairing: "Refresh",
  pairingRefreshed: "Started a new pairing code.",
  pairingOldCodeEnded: "The old one no longer works.",
  // The pre-product frame and the stepper (design-system 10.13).
  progressLabel: "Setup progress",
  stepChatMode: "Chat mode",
  stepPermissions: "Permissions",
  stepConnectionPrivacy: "Connection",
  stepExperience: "Experience",
  stepAccount: "Account",
  stepPassword: "Password",
  stepBackup: "Backup",
  stepProfile: "Profile",
  stepReady: "Ready",
  stepImport: "Import",
  stepPair: "Pair",
  // Pick your experience (10.13.1).
  experienceTitle: "Pick your experience",
  experienceSubtitle: "You can change your look in Settings.",
  continue: "Continue",
  // Permissions (phone only, decision 2026-10-25): asked once here, before the first call or message.
  permissionsTitle: "Allow the microphone and notifications",
  permissionsLead: "Calls and voice rooms need the microphone, and notifications bring new messages. You can change both later in Settings.",
  permissionMicrophone: "Microphone",
  permissionMicrophoneHint: "For calls and voice rooms",
  permissionNotifications: "Notifications",
  permissionNotificationsHint: "For messages while Yappers is closed",
  permissionFullScreen: "Calls on the locked screen",
  permissionFullScreenHint: "Lets calls show on the locked screen",
  permissionAllow: "Allow",
  permissionAllowed: "Allowed",
  permissionOpenSettings: "Open Settings",
  // Entry (10.13.2).
  welcomeTitle: "Welcome to Yappers",
  welcomeLead: "Start fresh, or bring your account to this device.",
  backToExperience: "Back to experiences",
  createAccount: "Create an account",
  createTitle: "I\u2019m new to Yappers",
  createDescription:
    "Create an account and save its 12 recovery words.",
  existingTitle: "I have an account",
  existingDescription: "Bring your account to this device.",
  importWithSeed: "Use recovery words",
  pairThisDevice: "Pair with another device",
  preparing: "Preparing",
  entryFailed: "That didn\u2019t work",
  // Create and backup (10.13.3).
  backupTitle: "Your recovery words",
  backupWarningTitle: "Keep these words secret",
  backupWarningBody:
    "They're your only backup, and anyone with them owns your account.",
  seedWords: "Recovery words",
  hideWords: "Hide words",
  hideWordsShort: "Hide",
  showWordsShort: "Show",
  backedUp: "I\u2019ve written them down",
  returnToWords: "Back to the words",
  verifyTitle: "Check your backup",
  verifyDetail: "Type the words at these positions from your list.",
  wordPosition: (position: number) => `Word ${position}`,
  wordCheckPlaceholder: "Type the word",
  wordCheckHelp: "Type each word exactly as it appears on your list.",
  showWord: "Show word",
  verifying: "Checking",
  backupOpening: "Opening your recovery words\u2026",
  backupResumeFailed: "Couldn't reopen your words",
  // Import (10.13.4).
  importTitle: "Import with recovery words",
  importSecurityNote:
    "Restores your account and admin access. Messages aren't included.",
  importSpacesNote:
    "Spaces return as your other devices sync, or via any member's invite link.",
  importSourceTitle: "Where is your data?",
  importSourceLead:
    "Your words bring the account back; choose where the messages, Spaces and settings come from.",
  importSourceDevice: "Another device is online",
  importSourceDeviceHint: "Sync from a device that is already signed in to this account.",
  importSourceFriend: "A trusted friend has a backup",
  importSourceFriendHint: "Ask the friend who keeps an encrypted copy of your account.",
  importSourceFile: "I have a backup file",
  importSourceFileHint: "Open the file you exported from Yappers.",
  importSourceEmpty: "Start empty",
  importSourceEmptyHint: "Enter the account now; your devices and a friend's copy sync in later.",
  seedWordLabel: (position: number) => `Word ${position}`,
  seedPasteHint: "Paste a full phrase, or type each word.",
  seedLengthLabel: "Number of words",
  seedLengthOption: (count: number) => `${count} words`,
  seedWordCount: (count: number) => `${count} of 12 or 24 words`,
  seedWordCountRequirement: "Enter exactly 12 or 24 recovery words.",
  seedWordStructureRequirement: "Use English words without numbers or punctuation.",
  showSeedWords: "Show words",
  clearSeedWords: "Clear",
  clearSeedConfirmTitle: "Clear the typed words?",
  clearSeedConfirmBody: "Every word you typed on this screen is removed.",
  clearSeedConfirmAction: "Clear words",
  leaveImportConfirmTitle: "Go back and clear the words?",
  leaveImportConfirmBody: "Every word you typed on this screen is removed when you leave it.",
  leaveImportConfirmAction: "Go back",
  importing: "Importing",
  import: "Import",
  // Profile setup (10.13.6).
  profileSetupTitle: "Set up your profile",
  profileSetupLead: "Add the name people see. A photo, About and Status are optional.",
  profilePreviewName: "Your display name",
  displayName: "Display name",
  displayNamePlaceholder: "Your name or a nickname",
  displayNameHelp: "People you add see this name. You can change it later.",
  displayNameRequired: "Add a name to continue.",
  displayNameCount: (count: number, limit: number) => `${count}/${limit}`,
  about: "About",
  aboutPlaceholder: "A line about you",
  aboutHelp: "Optional. Your accepted contacts see it.",
  profileStatus: "Profile status",
  profileStatusPlaceholder: "Available, busy or your own",
  profileStatusHelp: "Pick one or type your own, up to 15 characters.",
  profileStatusOptions: "Open profile status options",
  profileStatusTemplates: ["Available", "Busy", "Focusing", "Away"],
  profileStatusSuggested: "Suggested",
  profileStatusCustom: "Custom",
  profileStatusClear: "Clear status",
  profileStatusUseCustom: (value: string) => `Use \u201c${value}\u201d`,
  profileStatusOptionCount: (count: number) =>
    `${count} ${count === 1 ? "option" : "options"} available`,
  profileStatusChooseCustom: "Choose the custom status from the list before saving.",
  profileStatusCount: (count: number, limit: number) => `${count} / ${limit} characters`,
  profilePrivacy:
    "Your name may be seen by anyone. About and status are for friends only.",
  saveProfile: "Save profile",
  // Finalization and the handoff (10.13.7).
  finalizationTitle: "Your Yappers is ready",
  finalizationDetail: "Checked on this device.",
  finalizationIdentity: "Identity",
  finalizationIdentityReady: "Account identity is ready",
  finalizationDevice: "This device",
  finalizationDeviceSecured: "This device is ready",
  finalizationDeviceAttention: "This device needs attention",
  finalizationStorage: "Local storage",
  finalizationStorageReady: "Storage is ready",
  finalizationStorageDegraded: "Storage needs attention",
  finalizationStorageUnavailable: "Storage is unavailable",
  finalizationNetwork: "Network",
  finalizationNetworkUnconfigured: "Network not set up",
  finalizationNetworkWaiting: "Network is waiting for the account",
  finalizationNetworkStarting: "Network is starting",
  finalizationNetworkReady: "Network is ready",
  finalizationNetworkError: "Network reported an error",
  finalizationNetworkStopped: "Network is stopped",
  finalizationNetworkNonBlocking: "Yappers works offline, so you don't need to wait.",
  finalizationPreparing: "Opening your account\u2026",
  finalizationContinue: "Enter Yappers",
  handoffFrom: "Welcome",
  handoffTo: "Home",
  // Pairing, the joiner side (10.13.5).
  deviceNameLabel: "Name this device",
  pairDeviceHeading: "Pair this device",
  pairDeviceDetail:
    "On your other device, open Devices and choose Pair device. A phone scans this QR; a computer types the short code.",
  scanCodeStep: "Show a code on your other device (Devices, Pair device, Show a code instead), then scan it or type its short code here.",
  codeConnectingStep: "Reaching your other device with its code. Keep the code open there.",
  enterOtherCode: "Enter a code from your other device",
  enterOtherCodeHint: "Its short code (XXXXX-XXXXX) or its long code.",
  showCodeInstead: "Show a code instead",
  reachingOtherDevice: "Reaching your other device…",
  pairingQrCode: "Device pairing QR code",
  comparisonTitle: "Check the words",
  comparisonJoinerStep: "Your other device shows four words. Continue only if they are the same.",
  comparisonJoinerAccount: "Joining",
  comparisonNoName: "No name set",
  comparisonMatch: "They match",
  comparisonMismatch: "They don't match",
  comparisonJoinerConfirmed: "Now confirm on your other device.",
  comparisonWhy: "Why words?",
  comparisonWhyBody:
    "Matching words mean your two devices are talking to each other, not to someone who copied your code. No words on the other device? Choose \"They don't match\".",
  pairingCode: "Pairing code",
  copyPairingCode: "Copy",
  pairingCodeCopied: "Copied",
  pairingCodeCopyFailed: "The pairing code could not be copied.",
  expiresIn: (countdown: string) => `Expires in ${countdown}`,
  pairingExpiryAnnouncement: (
    threshold: "one_minute" | "thirty_seconds" | "ten_seconds" | "expired",
  ): string => {
    switch (threshold) {
      case "one_minute":
        return "The pairing code expires in less than one minute.";
      case "thirty_seconds":
        return "The pairing code expires in less than 30 seconds.";
      case "ten_seconds":
        return "The pairing code expires in less than 10 seconds.";
      case "expired":
        return "The pairing code expired.";
    }
  },
  codeExpired: "This code expired",
  accountSyncing: "Catching up with your device",
  accountSyncingDetail:
    "Your profile and friends are coming from your other device.",
  devicePreparing: "Installing",
  devicePreparingDetail: "Setting up this device securely.",
  pairingCancelling: "Cancelling pairing",
  pairingCancellingDetail: "Cleaning up this pairing.",
  pairingInterrupted: "Pairing was interrupted",
  pairingDiscardDetail: "Discard this unfinished pairing before starting again.",
  discardPairing: "Discard pairing",
  retryPairingDiscard: "Retry cleanup",
  pauseSync: "Pause sync",
  resumeSync: "Resume sync",
  historyUnavailable: "Bring one of your other devices online to retrieve account history.",
  pairingApprovalReceived: "Approval received. Keep your other device open and resume sync here.",
  pairingApprovalUnconfirmed: "This device has not received the approval yet. Resume if the other device approved, or return to setup and pair again.",
  pairingReturnTitle: "Return to setup?",
  pairingReturnDetail: "This removes the unfinished pairing and its keys from this device. Your other devices keep their data. If this device is still listed there, remove it before pairing again.",
  pairingReturnToSetup: "Return to setup",
  syncCanResume: "The sync can pick up where it left off.",
  resume: "Resume",
  retry: "Try again",
  diagnosticCode: (code: string) => `Diagnostic code: ${code}`,
  failureTitle: (reason: PairingFailure): string => {
    switch (reason) {
      case "timed_out":
        return "Pairing timed out";
      case "source_unavailable":
        return "Other device not found";
      case "device_limit":
        return "Device limit reached";
      case "words_mismatch":
      case "words_rejected":
      case "words_timed_out":
      case "invitation_ended":
      case "invitation_expired":
      case "invitation_unreachable":
        return "Pairing stopped";
      case "keystore_unavailable":
        return "This device can't keep its keys";
      case "interrupted":
        return "Pairing was interrupted";
      case "withdrawn":
        return "Pairing approval withdrawn";
      case "sync_refused":
        return "Sync didn't finish";
      case "failed":
        return "Pairing could not be completed";
    }
  },
  failureDetail: (reason: PairingFailure): string =>
    reason === "withdrawn"
      ? "Your other device reports that this device was removed or its approval was withdrawn. Return to setup to pair again."
      : reason === "sync_refused"
        ? "Part of your account didn't sync. Keep both devices open on the latest Yappers, then resume."
        : commandErrorMessage("en", "pairing_" + reason, "onboarding.failureDetail"),
  error: (code: string): string => commandErrorMessage("en", code, "onboarding.error"),
} as const;
