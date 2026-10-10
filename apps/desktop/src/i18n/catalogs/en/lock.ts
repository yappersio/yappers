// The app password and the lock screen (test round 1, T30; Telegram Desktop's local passcode is the
// model): the lock screen and the startup prompt, the lock button, what a refused entry says, the
// call surfaces a locked app still shows, Settings > Privacy's app password group and onboarding's
// optional password step. A password protects this device only, which the words say wherever they
// could be read as the account's.

/** "1 second", "20 seconds"; a wait of a minute or more names both. */
function wait(minutes: number, seconds: number): string {
  const minutePart = `${minutes} minute${minutes === 1 ? "" : "s"}`;
  const secondPart = `${seconds} second${seconds === 1 ? "" : "s"}`;
  if (minutes === 0) return secondPart;
  return seconds === 0 ? minutePart : `${minutePart} ${secondPart}`;
}

const STRENGTH = { weak: "Weak", fair: "Fair", good: "Good", strong: "Strong" } as const;

/** The panic and deadhand triggers (test round 1, T44), as a sentence names them. */
const TRIGGER_NAMES = {
  panic: "the panic shortcut",
  duress: "the duress password",
  inactivity: "the inactivity wipe",
} as const;

/** "a", "a and b", "a, b and c". */
function nameList(names: readonly string[]): string {
  if (names.length <= 1) return names.join("");
  return `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}

export const lockMessages = {
  // The lock screen and the startup prompt.
  lockedTitle: "Yappers is locked",
  startupTitle: "Welcome back",
  lockedLead: "Enter your password to unlock Yappers. It keeps running in the background.",
  startupLead: "Enter your password to start Yappers. Nothing connects until you do.",
  unnamedAccount: "Your account",
  passwordLabel: "Password",
  unlock: "Unlock",
  capsLock: "Caps Lock is on",
  waitOver: "You can try again now.",
  unreadableTitle: "Yappers could not check the app lock",
  unreadableLead: "Nothing is shown until it can. Your data is unchanged.",

  // What a refused entry or command says; a wrong or backed-off entry adds the wait.
  refusal: (code: string): string => {
    switch (code) {
      case "app_password_wrong":
        return "That password is not right.";
      case "app_password_throttled":
        return "Too many wrong passwords.";
      case "app_password_current_required":
        return "Enter your current password.";
      case "app_password_empty":
        return "Enter a password.";
      case "app_password_too_long":
        return "That password is too long. Use at most 1,024 bytes (about 1,000 characters).";
      case "app_locked":
        return "Yappers locked meanwhile. Unlock it, then try again.";
      case "app_password_not_set":
        return "No app password is set on this device.";
      case "app_password_no_account":
        return "This device has no account yet.";
      case "app_password_keystore_unavailable":
        return "This computer's secure storage is not available right now. Nothing was changed.";
      case "app_password_keystore_failed":
        return "This computer's secure storage refused the change. Nothing was changed.";
      case "app_password_conflict":
        return "This device's keys changed while you were working. Nothing was changed; try again.";
      case "app_password_restore_pending":
        return "Your account is still being restored. Try again once it finishes.";
      case "app_password_same_as_duress":
        return "That password is already used for something else in Yappers. Choose a different one.";
      case "backend_unavailable":
        return "Yappers's service is not responding. Try again in a moment.";
      default:
        return "Yappers could not do that. Nothing was changed.";
    }
  },
  retryIn: (minutes: number, seconds: number) => `Try again in ${wait(minutes, seconds)}.`,

  // The lock button and its key.
  lockNow: "Lock Yappers",
  lockFailed: "Yappers could not be locked. Try again.",

  // What a locked app still shows of a call: never who is calling, or where.
  incomingCall: "Incoming call",
  answerNeedsPassword: "Enter your password to answer.",
  accept: "Accept",
  decline: "Decline",
  inCall: "In a call",
  mute: "Mute",
  unmute: "Unmute",
  hangUp: "Hang up",
  callEnded: "That call ended before you could answer.",

  // The password fields shared by Settings and onboarding.
  fields: {
    currentLabel: "Current password",
    newLabel: "New password",
    repeatLabel: "Repeat the password",
    showPassword: "Show password",
    mismatch: "The two passwords are not the same.",
    same: "Choose a password different from the current one.",
    strengthTitle: "Password strength",
    strengthLabel: (level: "weak" | "fair" | "good" | "strong") =>
      `Password strength: ${STRENGTH[level]}`,
    strengthHint: (level: "weak" | "fair" | "good" | "strong") => {
      switch (level) {
        case "weak":
          return "Weak. Use 12 or more characters; a few unrelated words work well.";
        case "fair":
          return "Fair. A longer password, or one more word, makes it much harder to guess.";
        case "good":
          return "Good.";
        case "strong":
          return "Strong.";
      }
    },
    forgotTitle: "There is no reset",
    forgot:
      "If you forget this password, the only way back into this device's keys is to restore your account from its recovery words. Yappers cannot reset it.",
    deviceOnly: "This password protects this device only. Your other devices keep their own.",
  },

  // Settings > Privacy > App password.
  settings: {
    groupTitle: "App password",
    groupDescriptionOffMobile: "Ask for a password when Yappers starts. Use Lock now to lock this device.",
    groupDescriptionOnMobile: "Yappers asks for the password when it starts. Use Lock now at any time.",
    protectsMobile: "The lock keeps other people using this device out of Yappers. Device keys remain sealed until you enter the password after a restart. It does not protect a compromised device.",
    removeDescriptionMobile: "Yappers stops asking for a password. This device's keys return to its secure storage.",
    removeConfirmDescriptionMobile: "Yappers will stop asking for a password when it starts or locks. Anyone using this device can open Yappers. You can set a new password later.",
    idleDescriptionMobile: "Lock after this long without interacting with Yappers. Kept on this device.",
    groupDescriptionOff:
      "Ask for a password when Yappers starts, and lock Yappers with the lock button or Ctrl+L.",
    groupDescriptionOn:
      "Yappers asks for the password when it starts. Lock it any time with the lock button or Ctrl+L.",
    protects:
      "The lock keeps people at your computer out of Yappers and seals this device's keys until the password is entered. It does not stop someone who signs in to this computer's account and has the right tools.",
    setAction: "Set password",
    setDone: "The app password is set. Yappers asks for it when it starts.",
    changeTitle: "Change password",
    changeAction: "Change password",
    changeDone: "The password was changed.",
    removeTitle: "Remove password",
    removeDescription:
      "Yappers stops asking for a password. This device's keys go back to this computer's secure storage.",
    removeAction: "Remove password",
    removeDone: "The app password was removed.",
    removeConfirmTitle: "Remove the app password?",
    removeConfirmDescription:
      "Yappers will no longer ask for a password when it starts or locks, and anyone using this computer can open it. You can set a new password at any time.",
    removeConfirmAction: "Remove password",
    removeConfirmDeadhand: (triggers: readonly ("panic" | "duress" | "inactivity")[]): string =>
      `It also turns off ${nameList(triggers.map((trigger) => TRIGGER_NAMES[trigger]))}, which need the password.`,
    removeChanged: "The app password changed while you were deciding. Nothing was removed.",
    staleForm: "The app password changed in the meantime. Nothing was changed.",
    lockNowAction: "Lock now",
    idleLabel: "Lock automatically",
    idleDescription:
      "After this long without using the mouse or keyboard in Yappers. Kept on this device.",
    idleOption: (minutes: number): string => {
      if (minutes === 0) return "Never";
      if (minutes === 60) return "After 1 hour";
      return minutes === 1 ? "After 1 minute" : `After ${minutes} minutes`;
    },
    idleSaveFailed: "That choice could not be saved. It applies until Yappers restarts.",
  },

  // Onboarding's optional password step (create and import).
  onboarding: {
    title: "Protect this app with a password",
    lead: "Optional. Yappers asks for the password when it starts and whenever you lock it, and keeps this device's keys sealed until you enter it.",
    laterNote: "You can set, change or remove it later in Settings > Privacy.",
    skip: "Skip for now",
    emptyHint: "Enter a password, or choose Skip for now.",
  },
} as const;
