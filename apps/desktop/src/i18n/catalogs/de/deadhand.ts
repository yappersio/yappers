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
  panic: "die Panik-Tastenkombination",
  duress: "das Duress-Passwort",
  inactivity: "das Löschen bei Inaktivität",
} as const;

/** "3 days", "1 day". */
function days(count: number): string {
  const plural = new Intl.PluralRules("de-DE").select(count);
  return plural === "one" ? "1 Tag" : `${count} Tage`;
}

export const deadhandMessages = {
  // Settings > Privacy > Panic and deadhand.
  settings: {
    groupTitle: "Panik und Deadhand",
    groupDescription:
      "Lösche Yappers-Daten auf diesem Gerät schnell: per Tastenkombination, zweitem Passwort oder Zeitabstand.",
    // Phones have no system-wide shortcut, so their description leaves the panic shortcut out (#30).
    mobileGroupDescription:
      "Lösche Yappers-Daten auf diesem Gerät: per zweitem Passwort oder Zeitabstand.",
    unreadableTitle: "Diese Einstellungen konnten nicht gelesen werden",
    unreadable: "Nichts wurde geändert. Versuche es gleich erneut.",
    needsPasswordTitle: "Lege zuerst ein App-Passwort fest",
    needsPassword:
      "Dafür ist ein App-Passwort nötig. Wenn du es entfernst, werden sie ausgeschaltet.",
    // A trigger switch tapped without an app password says why, as a toast titled with the
    // trigger's group title that offers Set app password.
    needsPasswordFor: {
      panic: "Lege zuerst ein App-Passwort fest. Die Panik-Tastenkombination funktioniert nur damit.",
      duress: "Lege zuerst ein App-Passwort fest. Das Duress-Passwort funktioniert nur damit.",
      inactivity: "Lege zuerst ein App-Passwort fest. Das Löschen bei Inaktivität funktioniert nur damit.",
    },
    setPassword: "App-Passwort festlegen",
    wipeTitle: "Ein Löschen kann nicht rückgängig gemacht werden",
    wipe: "Löscht alle Yappers-Daten auf diesem Gerät. Andere behalten ihre Kopien und deine anderen Geräte werden nicht benachrichtigt. Nur deine Wiederherstellungswörter oder ein anderes Gerät stellen sie wieder her.",
    diskNote:
      "Auf der Festplatte nicht verschlüsselt, daher kann eine SSD Spuren gelöschter Daten behalten.",

    panicTitle: "Panik-Tastenkombination",
    panicDescription:
      "Drücke überall eine Tastenkombination und dann dein App-Passwort: Die Yappers-Daten auf diesem Gerät werden gelöscht.",
    shortcutLabel: "Tastenkombination",
    shortcutChange: "Tastenkombination ändern",
    shortcutWorks: "Funktioniert in jeder App.",
    shortcutUnavailable:
      "Diese Tastenkombination funktioniert nicht; eine andere App verwendet sie vielleicht. Wähle eine andere.",
    shortcutStarting: "Die Tastenkombination wird vorbereitet…",

    duressTitle: "Duress-Passwort",
    duressDescription:
      "Ein zweites Passwort. Beim Entsperren eingegeben, löscht es still die Yappers-Daten auf diesem Gerät.",
    duressIsSet: "Festgelegt",
    duressHidden: "Yappers zeigt es nicht erneut an.",
    duressChange: "Passwort ändern",

    inactivityTitle: "Löschen bei Inaktivität",
    inactivityDescription:
      "Wenn du so lange kein Konto auf diesem Gerät nutzt, werden die lokalen Daten dieses Kontos gelöscht.",
    inactivityLabel: "Löschen bei Inaktivität",
    inactivityChange: "Zeitraum ändern",
    inactivityOption: (count: number): string => days(count),
    inactivityDue: (when: string): string =>
      `Nutze vor dem ${when} ein beliebiges Konto auf diesem Gerät, um die lokalen Daten dieses Kontos zu behalten.`,
    inactivityClock:
      "Es zählt die letzte Nutzung eines beliebigen Kontos hier. Eine zurückgestellte Uhr kann das Löschen verhindern.",

    done: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      const name = TRIGGER_NAMES[trigger];
      const sentence = `${name[0]?.toUpperCase()}${name.slice(1)}`;
      switch (mode) {
        case "on":
          return `${sentence} ist an.`;
        case "change":
          return `${sentence} wurde geändert.`;
        case "off":
          return `${sentence} ist aus.`;
      }
    },
  },

  // The dialog behind each switch and Change button.
  dialog: {
    title: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      switch (mode) {
        case "on":
          return trigger === "panic"
            ? "Panik-Tastenkombination einschalten"
            : trigger === "duress"
              ? "Duress-Passwort einschalten"
              : "Löschen bei Inaktivität einschalten";
        case "change":
          return trigger === "panic"
            ? "Panik-Tastenkombination ändern"
            : trigger === "duress"
              ? "Duress-Passwort ändern"
              : "Inaktivitätszeitraum ändern";
        case "off":
          return trigger === "panic"
            ? "Panik-Tastenkombination ausschalten"
            : trigger === "duress"
              ? "Duress-Passwort ausschalten"
              : "Löschen bei Inaktivität ausschalten";
      }
    },
    lead: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      if (mode === "off") {
        return trigger === "duress"
          ? "Yappers vergisst das Duress-Passwort. Wenn du es eingibst, zählt es danach als falsches Passwort."
          : `Yappers verwendet ${TRIGGER_NAMES[trigger]} nicht mehr. Auf diesem Gerät wird nichts gelöscht.`;
      }
      switch (trigger) {
        case "panic":
          return "Wähle die Tasten, die die Löschanfrage öffnen.";
        case "duress":
          return "Wähle ein zweites Passwort, das still die Yappers-Daten auf diesem Gerät löscht.";
        case "inactivity":
          return "Wähle, wie lange du hier kein Konto nutzen kannst, bevor die lokalen Daten dieses Kontos gelöscht werden.";
      }
    },
    submit: (mode: DeadhandModeName): string => {
      switch (mode) {
        case "on":
          return "Einschalten";
        case "change":
          return "Speichern";
        case "off":
          return "Ausschalten";
      }
    },
    appPasswordLabel: "App-Passwort",
    appPasswordHint: "Bestätigt diese Änderung.",
    duressLabel: "Duress-Passwort",
    duressRepeatLabel: "Duress-Passwort wiederholen",
    showPassword: "Passwort anzeigen",
    periodLabel: "Löschen bei Inaktivität",
    shortcutLabel: "Tastenkombination",
    shortcutHint: "Füge Strg, Alt oder Win hinzu, damit Tippen es nicht auslöst.",
    shortcutNeedsModifier: "Füge dieser Taste Strg, Alt oder Win hinzu.",
    shortcutRecord: "Tastenkombination wählen",
    shortcutRecording: "Drücke die Tasten… (Esc bricht ab)",
    proofTitle: "Bestätige deine Wiederherstellungswörter",
    proofWordsLead:
      "Nach einem Löschen brauchst du diese Wörter. Gib die gefragten ein.",
    proofWord: (position: number): string => `Wort ${position}`,
    showWord: "Wort anzeigen",
    proofUseDevice: "Anderes Gerät verwenden",
    proofUseWords: "Wiederherstellungswörter verwenden",
    proofDeviceLead:
      "Du brauchst ein anderes Gerät zum Wiederherstellen. Wir prüfen, ob eines da ist.",
    proofNoWordsLead:
      "Deine Wiederherstellungswörter sind nicht auf diesem Gerät, daher brauchst du ein anderes Gerät zum Wiederherstellen.",
  },

  // The shared confirmation before a trigger is armed or cleared.
  confirm: {
    title: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      const name = TRIGGER_NAMES[trigger];
      const sentence = `${name[0]?.toUpperCase()}${name.slice(1)}`;
      return mode === "on" ? `${sentence} einschalten?` : `${sentence} ausschalten?`;
    },
    description: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      if (mode === "off") {
        return trigger === "duress"
          ? "Wenn du es eingibst, zählt es als falsches Passwort."
          : "Auf diesem Gerät wird nichts gelöscht.";
      }
      switch (trigger) {
        case "panic":
          return "Die Tastenkombination plus dein App-Passwort löschen die Yappers-Daten auf diesem Gerät. Das kann nicht rückgängig gemacht werden.";
        case "duress":
          return "Beim Entsperren eingegeben, löscht es still die Yappers-Daten auf diesem Gerät. Das kann nicht rückgängig gemacht werden.";
        case "inactivity":
          return "Nutzt du hier kein Konto rechtzeitig, werden die lokalen Daten dieses Kontos endgültig gelöscht.";
      }
    },
    action: (mode: DeadhandModeName): string => (mode === "on" ? "Einschalten" : "Ausschalten"),
    changed: "Diese Einstellungen haben sich geändert, während du überlegt hast. Nichts wurde geändert.",
  },

  // The panic prompt, in the look's own card.
  panic: {
    title: "Yappers-Daten auf diesem Gerät löschen?",
    lead: "Alles, was Yappers hier aufbewahrt, wird gelöscht. Das kann nicht rückgängig gemacht werden.",
    passwordLabel: "App-Passwort",
    wipe: "Daten löschen",
    cancel: "Abbrechen",
    wiping: "Yappers-Daten auf diesem Gerät werden gelöscht. Yappers startet gleich neu.",
    turnedOff: "Die Panik-Tastenkombination wurde ausgeschaltet. Nichts wurde gelöscht.",
    shortcutFailed: (keys: string): string =>
      `Yappers konnte die Panik-Tastenkombination ${keys} nicht übernehmen. Eine andere App verwendet sie vielleicht.`,
  },

  // What a form's own check says before anything is sent.
  problem: (problem: string): string => {
    switch (problem) {
      case "password_empty":
        return "Gib dein App-Passwort ein.";
      case "password_too_long":
        return "Zu lang. Verwende höchstens etwa 1.000 Zeichen.";
      case "duress_empty":
        return "Gib das Duress-Passwort ein.";
      case "duress_too_long":
        return "Zu lang. Verwende höchstens etwa 1.000 Zeichen.";
      case "duress_mismatch":
        return "Die beiden Duress-Passwörter stimmen nicht überein.";
      case "shortcut_missing":
        return "Wähle zuerst eine Tastenkombination.";
      case "shortcut_unchanged":
        return "Das ist bereits die Panik-Tastenkombination.";
      case "shortcut_voice":
        return "Push-to-Talk verwendet diese Tastenkombination bereits. Wähle eine andere.";
      case "shortcut_unavailable":
        return "Diese Tastenkombination ist nicht verfügbar. Wähle eine andere.";
      case "period_unchanged":
        return "Das ist bereits der Zeitraum.";
      case "proof_incomplete":
        return "Gib alle drei Wörter ein.";
      case "locked":
        return "Yappers ist gesperrt. Entsperre es und versuche es dann erneut.";
      case "stale":
        return "Diese Einstellungen haben sich inzwischen geändert. Nichts wurde geändert.";
      default:
        return "Yappers konnte das nicht tun. Nichts wurde geändert.";
    }
  },

  // The refusals of the deadhand commands (the app password's own are in `lock.refusal`).
  refusal: (code: string): string => commandErrorMessage("de", code, "deadhand.refusal"),
} as const;
