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
      "Wipe everything Yappers keeps on this device without opening Yappers: with a shortcut, with a second password, or when you stay away too long. Every trigger asks for your app password.",
    unreadableTitle: "Yappers could not read these settings",
    unreadable: "Nothing was changed. Try again in a moment.",
    needsPasswordTitle: "Set an app password first",
    needsPassword:
      "These triggers need an app password (above). Removing the password turns all of them off.",
    wipeTitle: "A wipe cannot be undone",
    wipe: "It deletes this device's account keys, messages, Space histories, files, caches, settings and logs, ends any call or transfer, and restarts Yappers as if it were just installed. Other people keep their copies, and your other devices are not told: remove this device in Settings > Devices from one of them. Afterwards only your recovery words, or another device of your account, bring the account back.",
    diskNote:
      "Yappers's files are not encrypted on disk, so on a solid-state drive deleted data can stay readable to forensic tools until the drive reuses the space. These settings belong to this device; your other devices keep their own.",

    panicTitle: "Panic shortcut",
    panicDescription:
      "Press a key combination anywhere, even while Yappers sits in the tray. Yappers asks for your app password and, if it is right, wipes this device.",
    panicSwitch: "Wipe this device with a shortcut",
    shortcutLabel: "Shortcut",
    shortcutChange: "Change shortcut",
    shortcutWorks: "Works in every app.",
    shortcutUnavailable:
      "Yappers could not take this shortcut, so it does nothing right now. Another app may be using it: choose another.",
    shortcutStarting: "Getting the shortcut ready…",

    duressTitle: "Duress password",
    duressDescription:
      "A second password. Entered where Yappers asks for your app password, when it starts or on the lock screen, it wipes this device without a word and Yappers opens as a fresh install. Yappers checks it exactly as it checks the real one, so nothing tells them apart.",
    duressSwitch: "Wipe this device with a second password",
    duressLabel: "Duress password",
    duressIsSet: "Set. Yappers does not show it again.",
    duressChange: "Change duress password",

    inactivityTitle: "Wipe after time away",
    inactivityDescription:
      "If Yappers is not unlocked for this long, it wipes this device: at its next start, before it asks for anything, or while it sits locked in the tray.",
    inactivitySwitch: "Wipe this device after time away",
    inactivityLabel: "Wipe after",
    inactivityChange: "Change period",
    inactivityOption: (count: number): string => days(count),
    inactivityDue: (when: string): string =>
      `Wipes on ${when} unless you unlock Yappers before then.`,
    inactivityClock:
      "It counts from the last time Yappers was unlocked. Moving this computer's clock back can defeat it.",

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
          return "Choose the keys that open the wipe prompt. Pressing them asks for your app password and, if it is right, wipes this device.";
        case "duress":
          return "Choose a second password. Entering it where Yappers asks for your app password wipes this device without a word.";
        case "inactivity":
          return "Choose how long Yappers may go without being unlocked before it wipes this device.";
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
    shortcutHint: "Include Ctrl, Alt or Win, so typing can never set it off. Shift alone is not enough.",
    shortcutNeedsModifier: "Add Ctrl, Alt or Win to that key.",
    shortcutRecord: "Choose a shortcut",
    shortcutRecording: "Press the keys… (Esc cancels)",
    proofTitle: "Show that you saved your recovery words",
    proofWordsLead:
      "After a wipe, your recovery words or another of your devices are the only way back into your account. Enter these words from your recovery phrase.",
    proofWord: (position: number): string => `Word ${position}`,
    showWord: "Show word",
    proofUseDevice: "Use another device instead",
    proofUseWords: "Enter recovery words instead",
    proofDeviceLead:
      "Yappers checks that another device of your account is set up. After a wipe you can bring the account back by pairing from it.",
    proofNoWordsLead:
      "This device does not hold your recovery words, so Yappers checks that another device of your account is set up. After a wipe you can bring the account back by pairing from it.",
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
          ? "Yappers forgets the duress password, and typing it will count as a wrong password. You can set a new one at any time."
          : `Yappers stops using ${TRIGGER_NAMES[trigger]}. Nothing on this device is deleted. You can turn it on again at any time.`;
      }
      switch (trigger) {
        case "panic":
          return "From now on, pressing the shortcut and entering your app password erases this device: your account keys, messages, files and settings. It cannot be undone, and it ends any call or transfer. Only your recovery words or another device bring the account back.";
        case "duress":
          return "From now on, entering the duress password where Yappers asks for your app password erases this device without a word: your account keys, messages, files and settings. It cannot be undone. Only your recovery words or another device bring the account back.";
        case "inactivity":
          return "From now on, Yappers erases this device if it is not unlocked for the chosen time: your account keys, messages, files and settings. It cannot be undone. Only your recovery words or another device bring the account back.";
      }
    },
    action: (mode: DeadhandModeName): string => (mode === "on" ? "Turn on" : "Turn off"),
    changed: "These settings changed while you were deciding. Nothing was changed.",
  },

  // The panic prompt, in the look's own card.
  panic: {
    title: "Wipe this device?",
    lead: "This erases your account keys, messages, files and settings from this computer and restarts Yappers as if it were just installed. A call or file transfer that is running ends. It cannot be undone. Enter your app password to go on.",
    passwordLabel: "App password",
    wipe: "Wipe this device",
    cancel: "Cancel",
    wiping: "Wiping this device. Yappers restarts in a moment.",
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
        return "That password is too long. Use at most 1,024 bytes (about 1,000 characters).";
      case "duress_empty":
        return "Enter the duress password.";
      case "duress_too_long":
        return "That password is too long. Use at most 1,024 bytes (about 1,000 characters).";
      case "duress_mismatch":
        return "The two duress passwords are not the same.";
      case "shortcut_missing":
        return "Choose a shortcut first.";
      case "shortcut_unchanged":
        return "That is already the panic shortcut.";
      case "shortcut_voice":
        return "Push-to-talk already uses this key combination. Choose another.";
      case "shortcut_unavailable":
        return "Yappers could not take that shortcut. Another app may be using it: choose another.";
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
  refusal: (code: string): string => {
    switch (code) {
      case "deadhand_recovery_proof_required":
        return "Show that you saved your recovery words first.";
      case "deadhand_recovery_words_wrong":
        return "Those words do not match your recovery phrase. Check the numbers and try again.";
      case "deadhand_recovery_words_unavailable":
        return "This device holds no recovery words to check. Use another device instead.";
      case "deadhand_no_other_device":
        return "Your account has no other device set up. Enter your recovery words, or pair another device first.";
      case "deadhand_duress_same_as_password":
        return "That is your app password. Choose a different duress password.";
      case "deadhand_shortcut_invalid":
        return "That shortcut can't be used. Choose Ctrl, Alt or Win with a key.";
      case "deadhand_period_invalid":
        return "Choose one of the offered periods.";
      case "deadhand_panic_off":
        return "The panic shortcut is off. Nothing was wiped.";
      case "deadhand_wiping":
        return "A wipe is already running. Yappers restarts in a moment.";
      case "deadhand_failed":
        return "Yappers could not do that. Nothing was changed.";
      case "deadhand_wipe_unfinished":
        return "Yappers could not finish a wipe. Nothing opens until it does: restart Yappers to try again.";
      default:
        return "Yappers could not do that. Nothing was changed.";
    }
  },
} as const;
