import { commandErrorMessage } from "../../commandErrors";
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
  backgroundChange: "Change lock background",
  unnamedAccount: "Your account",
  passwordLabel: "Password",
  unlock: "Unlock",
  // Content-free facts under the identity while the app is locked (#171).
  ambient: {
    active: "Yappers is active",
    mirroring: (count: number) =>
      count === 1 ? "Mirroring 1 Space" : `Mirroring ${count} Spaces`,
    holdingBackups: (count: number) =>
      count === 1 ? "Holding 1 friend's backup" : `Holding ${count} friends' backups`,
    standardMode: "Standard connection",
    privateMode: "Private connection",
  },
  capsLock: "Caps Lock is on",
  waitOver: "You can try again now.",
  unreadableTitle: "Couldn't check the app lock",
  unreadableLead: "Nothing is shown until it can. Your data is unchanged.",

  // What a refused entry or command says; a wrong or backed-off entry adds the wait.
  refusal: (code: string): string => commandErrorMessage("en", code, "lock.refusal"),
  retryIn: (minutes: number, seconds: number) => `Try again in ${wait(minutes, seconds)}.`,

  // The lock button and its key.
  lockNow: "Lock Yappers",
  lockFailed: "Yappers could not be locked. Try again.",
  // Locking by hand while this device streams (issue #133): the lock ends the stream; a call goes on.
  liveConfirm: {
    title: "Lock Yappers?",
    description: (stream: "screen" | "camera", inCall: boolean): string =>
      `${stream === "camera" ? "Locking turns off your camera." : "Locking ends your stream."}${
        inCall ? " Your call keeps going behind the lock." : ""}`,
    action: "Lock",
  },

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
          return "Fair. Add another word to make it stronger.";
        case "good":
          return "Good.";
        case "strong":
          return "Strong.";
      }
    },
    forgotTitle: "There is no reset",
    forgot:
      "Forget it and you'll need your recovery words. Yappers can't reset it.",
    deviceOnly: "Protects this device only.",
  },

  // Settings > Privacy > App password.
  settings: {
    groupTitle: "App password",
    groupDescriptionOffMobile: "Ask for a password when Yappers starts.",
    groupDescriptionOnMobile: "Yappers asks for the password when it starts.",
    protectsMobile: "Keeps others on this device out. Can't protect a hacked device.",
    removeDescriptionMobile: "Yappers stops asking for a password.",
    removeConfirmDescriptionMobile: "Anyone using this device can open Yappers.",
    idleDescriptionMobile: "Locks after this long unused, never during a call or stream.",
    groupDescriptionOff:
      "Ask for a password at start. Lock any time with Ctrl+L.",
    groupDescriptionOn:
      "Asks for the password at start. Lock any time with Ctrl+L.",
    protects:
      "Keeps people at your computer out, but not someone who takes over your login.",
    setAction: "Set password",
    setDone: "Password set.",
    changeTitle: "Change password",
    changeAction: "Change password",
    changeDone: "Password changed.",
    removeTitle: "Remove password",
    removeDescription:
      "Yappers stops asking for a password.",
    removeAction: "Remove password",
    removeDone: "Password removed.",
    removeConfirmTitle: "Remove the app password?",
    removeConfirmDescription:
      "Anyone using this computer can open Yappers.",
    removeConfirmAction: "Remove password",
    removeConfirmDeadhand: (triggers: readonly ("panic" | "duress" | "inactivity")[]): string =>
      `It also turns off ${nameList(triggers.map((trigger) => TRIGGER_NAMES[trigger]))}, which need the password.`,
    removeChanged: "The app password changed while you were deciding. Nothing was removed.",
    staleForm: "The app password changed in the meantime. Nothing was changed.",
    lockNowAction: "Lock now",
    idleLabel: "Lock automatically",
    idleDescription:
      "After this long without mouse or keyboard use, never during a call or stream.",
    idleOption: (minutes: number): string => {
      if (minutes === 0) return "Never";
      if (minutes === 60) return "After 1 hour";
      return minutes === 1 ? "After 1 minute" : `After ${minutes} minutes`;
    },
    idleSaveFailed: "That choice could not be saved. It applies until Yappers restarts.",
  },

  // Settings > Privacy > Lock: the three switches and their password check (phone; desktop shows
  // the first only).
  lockGroup: {
    title: "Lock",
    askOnOpen: "Require password to open",
    biometric: "Use fingerprint or face",
    callsRequireUnlock: "Unlock to answer calls",
    reauthTitle: "Enter your app password",
    reauthAction: "Confirm",
    passwordLabel: "App password",
    needPassword: "Turn on “Require password to open” first.",
    wrong: "Wrong password. Nothing was changed.",
    throttled: "Too many tries. Try again later.",
    failed: "That could not be changed. Try again.",
    biometricOn: "Fingerprint unlock is on.",
    biometricOff: "Fingerprint unlock is off.",
    biometricCancelled: "Nothing was changed.",
    biometricChanged: "Fingerprints changed on this phone. Enter your app password and turn it on again.",
    biometricLockout: "Too many tries. Enter your app password.",
    callsOn: "Calls ask for the phone's unlock.",
    callsOff: "Calls can be answered on the lock screen.",
    promptTitle: "Unlock Yappers",
    promptUsePassword: "Use app password",
    unlockWithBiometric: "Use fingerprint",
  },

  // Onboarding's optional password step (create and import).
  onboarding: {
    title: "Protect with a password",
    lead: "Optional. Yappers asks for it at start and when you lock it.",
    laterNote: "You can set, change or remove it later in Settings > Privacy.",
    skip: "Skip for now",
    emptyHint: "Enter a password, or choose Skip for now.",
  },
} as const;
