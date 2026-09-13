import type { PairingFailure } from "../../../bridge/backend";
import { platformVaultErrorMessage } from "./feedback";

export const onboardingMessages = {
  account: "Your Hub account",
  startFresh: "Start with a new identity",
  useExistingAccount: "Bring an existing identity",
  createAccount: "Create new account",
  preparing: "Preparing",
  importWithSeed: "Import with seed",
  pairThisDevice: "Pair this device",
  importAccount: "Import account",
  importSecurityNote:
    "Import restores identity and root administrator authority on this device. Account history still requires an existing device or backup.",
  seedWords: "Seed words",
  seedWordLabel: (position: number) => `Word ${position}`,
  seedPasteHint: "Paste a full phrase, or edit each word.",
  seedWordCount: (count: number) => `${count} of 12 or 24 words`,
  seedWordCountRequirement: "Enter exactly 12 or 24 English BIP39 words.",
  seedWordStructureRequirement:
    "Use English words without numbers or punctuation.",
  clearSeedWords: "Clear all",
  hideSeedWords: "Hide seed words",
  showSeedWords: "Show seed words",
  hide: "Hide",
  show: "Show",
  importing: "Importing",
  import: "Import",
  backupSeedWords: "Back up your seed words",
  backupSecurityNote: "These words are the only administrator backup for your account.",
  backedUp: "I backed them up",
  returnToWords: "Return to seed words",
  verifyBackup: "Verify your backup",
  wordPosition: (position: number) => `Word ${position}`,
  wordsDidNotMatch: "The words did not match.",
  verifying: "Verifying",
  verifyAndContinue: "Verify and continue",
  profileSetupTitle: "Set up your profile",
  profileSetupOptional:
    "Optional for this create session. You can skip and edit it later.",
  profilePreviewName: "Your display name",
  displayName: "Display name",
  about: "About",
  profileStatus: "Profile status",
  profileStatusOptions: "Open profile status options",
  profileStatusTemplates: ["Available", "Busy", "Focusing", "Away"],
  profileStatusSuggested: "Suggested",
  profileStatusCustom: "Custom",
  profileStatusClear: "Clear status",
  profileStatusUseCustom: (value: string) => `Use “${value}”`,
  profileStatusOptionCount: (count: number) =>
    `${count} ${count === 1 ? "option" : "options"} available`,
  profileStatusChooseCustom:
    "Choose the custom status from the list before saving.",
  profileStatusCount: (count: number, limit: number) =>
    `${count} of ${limit} characters`,
  profilePrivacy:
    "Display names are not globally unique and may be visible before friendship. About and status are shared with accepted contacts. Status is not live presence.",
  skipProfile: "Skip for now",
  saveProfile: "Save profile",
  savingProfile: "Saving profile",
  finalizationTitle: "Your Hub is ready",
  finalizationDetail: "Verified from the current local state.",
  finalizationIdentity: "Identity",
  finalizationIdentityReady: "Account identity is ready",
  finalizationDevice: "This device",
  finalizationDeviceSecured: "Device authority is installed",
  finalizationDeviceAttention: "Local device state needs attention",
  finalizationStorage: "Local storage",
  finalizationStorageReady: "Store is ready",
  finalizationStorageDegraded: "Content storage is degraded",
  finalizationStorageUnavailable: "Store is unavailable",
  finalizationNetwork: "Local network",
  finalizationNetworkUnconfigured: "Network is not configured",
  finalizationNetworkWaiting: "Network is waiting for the account",
  finalizationNetworkStarting: "Network is starting",
  finalizationNetworkReady: "Network is ready",
  finalizationNetworkError: "Network reported an error",
  finalizationNetworkStopped: "Network is stopped",
  finalizationNetworkNonBlocking:
    "Network state does not block this offline-capable account.",
  finalizationPreparing: "Preparing workspace",
  finalizationContinue: "Enter Hub",
  accountSyncing: "Syncing account",
  accountSyncingDetail:
    "Your profile, friends, and account data are being retrieved from your previous devices.",
  devicePreparing: "Preparing device",
  devicePreparingDetail: "Keys for this device are being installed securely.",
  pairingCancelling: "Cancelling pairing",
  pairingInterrupted: "Pairing was interrupted",
  pairingDiscardDetail: "Discard this unfinished pairing before starting again.",
  discardPairing: "Discard pairing",
  retryPairingDiscard: "Retry cleanup",
  pairingCancellingDetail: "Cleaning up this pairing.",
  resumeSync: "Resume sync",
  resumingSync: "Resuming sync",
  historyUnavailable:
    "Bring one of your previous devices online to retrieve account history.",
  syncCanResume: "The interrupted sync can resume from its safe checkpoint.",
  retrySync: "Retry sync",
  pairDeviceHeading: "Pair this device",
  pairDeviceDetail: "Approve this QR code from a device where your account is already open.",
  pairingQrCode: "Device pairing QR code",
  copyPairingCode: "Copy pairing code",
  pairingCodeCopied: "Pairing code copied",
  pairingCodeCopyFailed: "Pairing code could not be copied.",
  pairingExpiryAnnouncement: (
    threshold: "one_minute" | "thirty_seconds" | "ten_seconds" | "expired",
  ): string => {
    switch (threshold) {
      case "one_minute":
        return "Pairing code expires in less than one minute.";
      case "thirty_seconds":
        return "Pairing code expires in less than 30 seconds.";
      case "ten_seconds":
        return "Pairing code expires in less than 10 seconds.";
      case "expired":
        return "Pairing code expired.";
    }
  },
  codeExpired: "Code expired",
  waitingForNewState: "Waiting for new status",
  timeRemaining: (countdown: string) => `${countdown} remaining`,
  cancelling: "Cancelling",
  diagnosticCode: (code: string) => `Diagnostic code: ${code}`,
  failureTitle: (reason: PairingFailure): string => {
    switch (reason) {
      case "timed_out":
        return "Pairing timed out";
      case "source_unavailable":
        return "Other device not found";
      case "interrupted":
        return "Pairing was interrupted";
      case "failed":
        return "Pairing could not be completed";
    }
  },
  failureDetail: (reason: PairingFailure): string => {
    switch (reason) {
      case "timed_out":
        return "Try again with a new QR code.";
      case "source_unavailable":
        return "Keep a device with your account online and try again.";
      case "interrupted":
        return "The connection was lost. You can restart safely.";
      case "failed":
        return "Check the connection and try again.";
    }
  },
  error: (code: string): string => {
    const platformVaultError = platformVaultErrorMessage(code);
    if (platformVaultError !== null) return platformVaultError;
    switch (code) {
      case "invalid_seed_phrase":
        return "Seed words are invalid.";
      case "seed_input_too_long":
        return "Seed input is too long.";
      case "backup_input_invalid":
      case "backup_verification_failed":
        return "The requested words did not match.";
      case "backup_not_pending":
        return "This backup step is no longer pending.";
      case "backup_resume_failed":
        return "Recovery words could not be reopened.";
      case "backup_response_invalid":
        return "The backup challenge could not be opened safely.";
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
        return "Account could not be prepared.";
    }
  },
} as const;
