import type { PairingFailure } from "../../../bridge/backend";

export const onboardingMessages = {
  account: "Your Hub account",
  createAccount: "Create new account",
  preparing: "Preparing",
  importWithSeed: "Import with seed",
  pairThisDevice: "Pair this device",
  importAccount: "Import account",
  importSecurityNote:
    "Import restores identity and root administrator authority on this device. Account history still requires an existing device or backup.",
  seedWords: "Seed words",
  seedWordCount: (count: number) => `${count} of 12 or 24 words`,
  seedWordCountRequirement: "Enter exactly 12 or 24 English BIP39 words.",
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
  accountSyncing: "Syncing account",
  accountSyncingDetail:
    "Your profile, friends, and account data are being retrieved from your previous devices.",
  devicePreparing: "Preparing device",
  devicePreparingDetail: "Keys for this device are being installed securely.",
  pairingCancelling: "Cancelling pairing",
  pairingCancellingDetail: "The connection is being closed securely.",
  resumeSync: "Resume sync",
  resumingSync: "Resuming sync",
  historyUnavailable:
    "Bring one of your previous devices online to retrieve account history.",
  syncCanResume: "The interrupted sync can resume from its safe checkpoint.",
  retrySync: "Retry sync",
  pairDeviceHeading: "Pair this device",
  pairDeviceDetail: "Approve this QR code from a device where your account is already open.",
  pairingQrCode: "Device pairing QR code",
  codeExpired: "Code expired",
  waitingForNewState: "Waiting for new status",
  timeRemaining: (countdown: string) => `${countdown} remaining`,
  copied: "Copied",
  copyCode: "Copy code",
  cancelling: "Cancelling",
  copyFailed: "Code could not be copied.",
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
