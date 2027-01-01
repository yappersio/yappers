import { commandErrorMessage } from "../../commandErrors";
// Panic and deadhand (test round 1, T44; Briar's panic button, GrapheneOS's duress PIN and Telegram's
// "delete my account if away for" are the models): Settings > Privacy's group, the dialog that turns a
// trigger on, changes it or turns it off (with its recovery-words check), the confirmations, and the
// panic prompt. A wipe erases this device only, which the words say wherever they could be read as the
// account's; they never claim a guarantee the app cannot keep (other people's copies, a solid-state
// drive's leftovers, the account's other devices).

export type DeadhandTriggerName = "panic" | "duress" | "inactivity";
export type DeadhandModeName = "on" | "change" | "off";

const TRIGGER_NAMES = {
  panic: "the panic shortcut",
  duress: "the duress password",
  inactivity: "the inactivity wipe",
} as const;

/** "3 days", "1 day". */
function days(count: number): string {
  return count === 1 ? "1 day" : `${count} days`;
}

export const deadhandMessages = {
  // Settings > Privacy > Panic and deadhand.
  settings: {
    groupTitle: "Panic and deadhand",
    groupDescription:
      "Quickly delete Yappers data on this device: by shortcut, second password or time away.",
    // Phones have no system-wide shortcut, so their description leaves the panic shortcut out (#30).
    mobileGroupDescription:
      "Delete Yappers data on this device: by second password or time away.",
    unreadableTitle: "Couldn't read these settings",
    unreadable: "Nothing was changed. Try again in a moment.",
    needsPasswordTitle: "Set an app password first",
    needsPassword:
      "These need an app password. Removing it turns them off.",
    // A trigger switch tapped without an app password says why, as a toast titled with the
    // trigger's group title that offers Set app password.
    needsPasswordFor: {
      panic: "Set an app password first. The panic shortcut works only with one.",
      duress: "Set an app password first. The duress password works only with one.",
      inactivity: "Set an app password first. The wipe after time away works only with one.",
    },
    setPassword: "Set app password",
    wipeTitle: "A wipe cannot be undone",
    wipe: "Deletes all Yappers data on this device. Others keep their copies and your other devices aren't told. Only your recovery words or another device restore it.",
    diskNote:
      "Not encrypted on disk, so an SSD may keep traces of deleted data.",

    panicTitle: "Panic shortcut",
    panicDescription:
      "Press a shortcut anywhere, then your app password: Yappers data on this device is deleted.",
    shortcutLabel: "Shortcut",
    shortcutChange: "Change shortcut",
    shortcutWorks: "Works in every app.",
    shortcutUnavailable:
      "This shortcut isn't working; another app may use it. Choose another.",
    shortcutStarting: "Getting the shortcut ready…",

    duressTitle: "Duress password",
    duressDescription:
      "A second password. Entered at unlock, it silently deletes Yappers data on this device.",
    duressIsSet: "Set",
    duressHidden: "Yappers does not show it again.",
    duressChange: "Change password",

    inactivityTitle: "Wipe after time away",
    inactivityDescription:
      "If you go this long without using any account on this device, this account’s data is deleted from this device.",
    inactivityLabel: "Wipe after",
    inactivityChange: "Change period",
    inactivityOption: (count: number): string => days(count),
    inactivityDue: (when: string): string =>
      `Use any account here before ${when} to keep this account’s data on this device.`,
    inactivityClock:
      "Counts from the last use of any account here. Setting the clock back can defeat it.",

    done: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      const name = TRIGGER_NAMES[trigger];
      switch (mode) {
        case "on":
          return `${name[0]?.toUpperCase()}${name.slice(1)} is on.`;
        case "change":
          return `${name[0]?.toUpperCase()}${name.slice(1)} was changed.`;
        case "off":
          return `${name[0]?.toUpperCase()}${name.slice(1)} is off.`;
      }
    },
  },

  // The dialog behind each switch and Change button.
  dialog: {
    title: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      switch (mode) {
        case "on":
          return trigger === "panic"
            ? "Turn on the panic shortcut"
            : trigger === "duress"
              ? "Turn on the duress password"
              : "Turn on the inactivity wipe";
        case "change":
          return trigger === "panic"
            ? "Change the panic shortcut"
            : trigger === "duress"
              ? "Change the duress password"
              : "Change the inactivity period";
        case "off":
          return trigger === "panic"
            ? "Turn off the panic shortcut"
            : trigger === "duress"
              ? "Turn off the duress password"
              : "Turn off the inactivity wipe";
      }
    },
    lead: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      if (mode === "off") {
        return trigger === "duress"
          ? "Yappers forgets the duress password. Typing it will then count as a wrong password."
          : `Yappers stops using ${TRIGGER_NAMES[trigger]}. Nothing on this device is deleted.`;
      }
      switch (trigger) {
        case "panic":
          return "Choose the keys that open the wipe prompt.";
        case "duress":
          return "Choose a second password that silently deletes Yappers data on this device.";
        case "inactivity":
          return "Choose how long you can leave all accounts unused before this account’s data is deleted from this device.";
      }
    },
    submit: (mode: DeadhandModeName): string => {
      switch (mode) {
        case "on":
          return "Turn on";
        case "change":
          return "Save";
        case "off":
          return "Turn off";
      }
    },
    appPasswordLabel: "App password",
    appPasswordHint: "Confirms this change.",
    duressLabel: "Duress password",
    duressRepeatLabel: "Repeat the duress password",
    showPassword: "Show password",
    periodLabel: "Wipe after",
    shortcutLabel: "Shortcut",
    shortcutHint: "Include Ctrl, Alt or Win so typing can't trigger it.",
    shortcutNeedsModifier: "Add Ctrl, Alt or Win to that key.",
    shortcutRecord: "Choose a shortcut",
    shortcutRecording: "Press the keys… (Esc cancels)",
    proofTitle: "Confirm your recovery words",
    proofWordsLead:
      "You'll need these words after a wipe. Enter the ones asked.",
    proofWord: (position: number): string => `Word ${position}`,
    showWord: "Show word",
    proofUseDevice: "Use another device",
    proofUseWords: "Use recovery words",
    proofDeviceLead:
      "You'll need another device to restore from. We'll check for one.",
    proofNoWordsLead:
      "Your recovery words aren't on this device, so you'll need another device to restore from.",
  },

  // The shared confirmation before a trigger is armed or cleared.
  confirm: {
    title: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      const name = TRIGGER_NAMES[trigger];
      return mode === "on" ? `Turn on ${name}?` : `Turn off ${name}?`;
    },
    description: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      if (mode === "off") {
        return trigger === "duress"
          ? "Typing it will count as a wrong password."
          : "Nothing on this device is deleted.";
      }
      switch (trigger) {
        case "panic":
          return "The shortcut plus your app password deletes Yappers data on this device. It can't be undone.";
        case "duress":
          return "Entering it at unlock silently deletes Yappers data on this device. It can't be undone.";
        case "inactivity":
          return "If you use no account here in time, this account’s data is permanently deleted from this device.";
      }
    },
    action: (mode: DeadhandModeName): string => (mode === "on" ? "Turn on" : "Turn off"),
    changed: "These settings changed while you were deciding. Nothing was changed.",
  },

  // The panic prompt, in the look's own card.
  panic: {
    title: "Delete Yappers data on this device?",
    lead: "Everything Yappers keeps here is deleted. It can't be undone.",
    passwordLabel: "App password",
    wipe: "Delete data",
    cancel: "Cancel",
    wiping: "Deleting Yappers data on this device. Yappers restarts in a moment.",
    turnedOff: "The panic shortcut was turned off. Nothing was wiped.",
    shortcutFailed: (keys: string): string =>
      `Yappers could not take the panic shortcut ${keys}. Another app may be using it.`,
  },

  // What a form's own check says before anything is sent.
  problem: (problem: string): string => {
    switch (problem) {
      case "password_empty":
        return "Enter your app password.";
      case "password_too_long":
        return "Too long. Use at most about 1,000 characters.";
      case "duress_empty":
        return "Enter the duress password.";
      case "duress_too_long":
        return "Too long. Use at most about 1,000 characters.";
      case "duress_mismatch":
        return "The two duress passwords are not the same.";
      case "shortcut_missing":
        return "Choose a shortcut first.";
      case "shortcut_unchanged":
        return "That is already the panic shortcut.";
      case "shortcut_voice":
        return "Push-to-talk already uses this key combination. Choose another.";
      case "shortcut_unavailable":
        return "That shortcut isn't available. Choose another.";
      case "period_unchanged":
        return "That is already the period.";
      case "proof_incomplete":
        return "Enter all three words.";
      case "locked":
        return "Yappers is locked. Unlock it, then try again.";
      case "stale":
        return "These settings changed in the meantime. Nothing was changed.";
      default:
        return "Yappers could not do that. Nothing was changed.";
    }
  },

  // The refusals of the deadhand commands (the app password's own are in `lock.refusal`).
  refusal: (code: string): string => commandErrorMessage("en", code, "deadhand.refusal"),
} as const;
