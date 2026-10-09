import type { PairingFailure } from "../../../bridge/backend";
import { platformVaultErrorMessage } from "./feedback";

export const onboardingMessages = {
  // The pre-product frame and the stepper (design-system 10.13).
  progressLabel: "Setup progress",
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
  experienceSubtitle: "Six ways to see the same Yappers. You can change this any time in Settings.",
  continue: "Continue",
  mobilePasswordLead: "A password is required on this platform to protect this device's keys.",
  mobilePasswordLater: "Managing this password in Settings requires native secure storage support.",
  // Entry (10.13.2).
  welcomeTitle: "Welcome to Yappers",
  welcomeLead: "Start a new account, or bring the one you already have to this device.",
  backToExperience: "Back to experiences",
  createAccount: "Create an account",
  createTitle: "I\u2019m new to Yappers",
  createDescription:
    "Start a new identity on this device. You\u2019ll write down 12 recovery words next.",
  existingTitle: "I already have Yappers",
  existingDescription: "Bring your account to this device.",
  importWithSeed: "Import with my recovery words",
  pairThisDevice: "Pair this device with another",
  preparing: "Preparing",
  entryFailed: "That didn\u2019t work",
  // Create and backup (10.13.3).
  backupTitle: "Your recovery words",
  backupWarningTitle: "Anyone with these words can take over your account",
  backupWarningBody:
    "They are the only administrator backup for your account. Write them down and keep them offline.",
  seedWords: "Recovery words",
  hideWords: "Hide words",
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
  backupResumeFailed: "Your recovery words could not be reopened",
  // Import (10.13.4).
  importTitle: "Import with recovery words",
  importSecurityNote:
    "Import restores identity and root administrator authority on this device. Account history still requires an existing device or backup.",
  importSpacesNote:
    "Your Spaces come back from your other devices as they sync. If none of them is online, open an invite link from any member of a Space to get it back.",
  seedWordLabel: (position: number) => `Word ${position}`,
  seedPasteHint: "Paste a full phrase, or type each word.",
  seedWordCount: (count: number) => `${count} of 12 or 24 words`,
  seedWordCountRequirement: "Enter exactly 12 or 24 English BIP39 words.",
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
  profileSetupOptional: "Optional for now. You can skip it and edit your profile later.",
  profilePreviewName: "Your display name",
  displayName: "Display name",
  displayNamePlaceholder: "Your name or a nickname",
  displayNameHelp: "People you add see this name. You can change it later.",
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
    "Display names are not globally unique and may be visible before friendship. About and status are shared with accepted contacts. Status is not live presence.",
  skipProfile: "Skip for now",
  saveProfile: "Save profile",
  savingProfile: "Saving profile",
  // Finalization and the handoff (10.13.7).
  finalizationTitle: "Your Yappers is ready",
  finalizationDetail: "Checked from this device\u2019s current state.",
  finalizationIdentity: "Identity",
  finalizationIdentityReady: "Account identity is ready",
  finalizationDevice: "This device",
  finalizationDeviceSecured: "Device authority is installed",
  finalizationDeviceAttention: "Local device state needs attention",
  finalizationStorage: "Local storage",
  finalizationStorageReady: "Store is ready",
  finalizationStorageDegraded: "Content storage is degraded",
  finalizationStorageUnavailable: "Store is unavailable",
  finalizationNetwork: "Network",
  finalizationNetworkUnconfigured: "Network is not configured",
  finalizationNetworkWaiting: "Network is waiting for the account",
  finalizationNetworkStarting: "Network is starting",
  finalizationNetworkReady: "Network is ready",
  finalizationNetworkError: "Network reported an error",
  finalizationNetworkStopped: "Network is stopped",
  finalizationNetworkNonBlocking: "Yappers works offline, so the network does not hold this step.",
  finalizationPreparing: "Opening your account\u2026",
  finalizationContinue: "Enter Yappers",
  handoffFrom: "Welcome",
  handoffTo: "Home",
  // Pairing, the joiner side (10.13.5).
  pairDeviceHeading: "Pair this device",
  pairDeviceDetail:
    "Scan this code from a device where your account is already open, then approve it there.",
  pairingQrCode: "Device pairing QR code",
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
  waitingForNewState: "Waiting for the other device to report back.",
  accountSyncing: "Catching up with your other device",
  accountSyncingDetail:
    "Your profile, friends and account data are coming from your other device.",
  devicePreparing: "Installing",
  devicePreparingDetail: "Keys for this device are being installed securely.",
  pairingCancelling: "Cancelling pairing",
  pairingCancellingDetail: "Cleaning up this pairing.",
  pairingInterrupted: "Pairing was interrupted",
  pairingDiscardDetail: "Discard this unfinished pairing before starting again.",
  discardPairing: "Discard pairing",
  retryPairingDiscard: "Retry cleanup",
  resumeSync: "Resume sync",
  historyUnavailable: "Bring one of your other devices online to retrieve account history.",
  syncCanResume: "The interrupted sync can resume from its safe checkpoint.",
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
        return "Your account has its most devices";
      case "interrupted":
        return "Pairing was interrupted";
      case "failed":
        return "Pairing could not be completed";
    }
  },
  failureDetail: (reason: PairingFailure): string => {
    switch (reason) {
      case "timed_out":
        return "Try again with a new code.";
      case "source_unavailable":
        return "Keep a device with your account online and try again.";
      case "device_limit":
        return "Remove a device on one of your other devices, then try again.";
      case "interrupted":
        return "The connection was lost. You can start again safely.";
      case "failed":
        return "Check the connection and try again.";
    }
  },
  error: (code: string): string => {
    const platformVaultError = platformVaultErrorMessage(code);
    if (platformVaultError !== null) return platformVaultError;
    switch (code) {
      case "invalid_seed_phrase":
        return "These recovery words are not valid.";
      case "seed_input_too_long":
        return "The pasted text is too long.";
      case "backup_input_invalid":
      case "backup_verification_failed":
        return "The requested words did not match.";
      case "backup_not_pending":
        return "This backup step is no longer pending.";
      case "backup_resume_failed":
        return "Recovery words could not be reopened.";
      case "backup_response_invalid":
        return "The backup check could not be opened safely.";
      case "invalid_display_name":
        return "Enter a display name.";
      case "display_name_too_long":
        return "The display name is too long.";
      case "profile_text_too_long":
        return "Profile text is too long.";
      case "invalid_profile_status":
        return "Profile status cannot contain line breaks or control characters.";
      case "profile_status_too_long":
        return "Profile status must be 15 characters or fewer.";
      case "profile_status_uncommitted":
        return "Choose the custom status from the list before saving.";
      case "profile_refresh_pending":
        return "The profile may be saved, but its current view has not refreshed.";
      case "account_exists":
        return "An account already exists on this device.";
      case "pairing_in_progress":
        return "Pairing is already in progress.";
      case "pairing_recovery_required":
        return "Resume the interrupted sync first.";
      case "pairing_not_active":
        return "Pairing is no longer active.";
      case "pairing_start_failed":
        return "Pairing could not be started.";
      default:
        return "The account could not be prepared.";
    }
  },
} as const;
