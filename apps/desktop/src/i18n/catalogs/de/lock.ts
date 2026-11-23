import { commandErrorMessage } from "../../commandErrors";
// The app password and the lock screen (test round 1, T30; Telegram Desktop's local passcode is the
// model): the lock screen and the startup prompt, the lock button, what a refused entry says, the
// call surfaces a locked app still shows, Settings > Privacy's app password group and onboarding's
// optional password step. A password protects this device only, which the words say wherever they
// could be read as the account's.

/** "1 second", "20 seconds"; a wait of a minute or more names both. */
function wait(minutes: number, seconds: number): string {
  const plural = new Intl.PluralRules("de-DE");
  const minutePart = `${minutes} ${plural.select(minutes) === "one" ? "Minute" : "Minuten"}`;
  const secondPart = `${seconds} ${plural.select(seconds) === "one" ? "Sekunde" : "Sekunden"}`;
  if (minutes === 0) return secondPart;
  return seconds === 0 ? minutePart : `${minutePart} ${secondPart}`;
}

const STRENGTH = { weak: "Schwach", fair: "Mittel", good: "Gut", strong: "Stark" } as const;

/** The panic and deadhand triggers (test round 1, T44), as a sentence names them. */
const TRIGGER_NAMES = {
  panic: "die Panik-Tastenkombination",
  duress: "das Duress-Passwort",
  inactivity: "das Löschen bei Inaktivität",
} as const;

/** "a", "a and b", "a, b and c". */
function nameList(names: readonly string[]): string {
  if (names.length <= 1) return names.join("");
  return `${names.slice(0, -1).join(", ")} und ${names[names.length - 1]}`;
}

export const lockMessages = {
  // The lock screen and the startup prompt.
  lockedTitle: "Yappers ist gesperrt",
  startupTitle: "Willkommen zurück",
  backgroundChange: "Sperrbildschirm-Hintergrund ändern",
  unnamedAccount: "Dein Konto",
  passwordLabel: "Passwort",
  unlock: "Entsperren",
  // Content-free facts under the identity while the app is locked (#171).
  ambient: {
    active: "Yappers ist aktiv",
    mirroring: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one" ? "Spiegelt 1 Space" : `Spiegelt ${count} Spaces`;
    },
    holdingBackups: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one"
        ? "Bewahrt das Backup von 1 Freund auf"
        : `Bewahrt die Backups von ${count} Freunden auf`;
    },
    standardMode: "Standardverbindung",
    privateMode: "Private Verbindung",
  },
  capsLock: "Feststelltaste ist an",
  waitOver: "Du kannst es jetzt erneut versuchen.",
  unreadableTitle: "Die App-Sperre konnte nicht geprüft werden",
  unreadableLead: "Nichts wird angezeigt, bis das möglich ist. Deine Daten sind unverändert.",

  // What a refused entry or command says; a wrong or backed-off entry adds the wait.
  refusal: (code: string): string => commandErrorMessage("de", code, "lock.refusal"),
  retryIn: (minutes: number, seconds: number) => `Versuche es in ${wait(minutes, seconds)} erneut.`,

  // The lock button and its key.
  lockNow: "Yappers sperren",
  lockFailed: "Yappers konnte nicht gesperrt werden. Versuche es erneut.",
  // Locking by hand while this device streams (issue #133): the lock ends the stream; a call goes on.
  liveConfirm: {
    title: "Yappers sperren?",
    description: (stream: "screen" | "camera", inCall: boolean): string =>
      `${stream === "camera" ? "Beim Sperren wird deine Kamera ausgeschaltet." : "Beim Sperren endet dein Stream."}${
        inCall ? " Dein Anruf läuft hinter der Sperre weiter." : ""}`,
    action: "Sperren",
  },

  // What a locked app still shows of a call: never who is calling, or where.
  incomingCall: "Eingehender Anruf",
  answerNeedsPassword: "Gib dein Passwort ein, um anzunehmen.",
  accept: "Annehmen",
  decline: "Ablehnen",
  inCall: "Im Anruf",
  mute: "Stummschalten",
  unmute: "Ton an",
  hangUp: "Auflegen",
  callEnded: "Dieser Anruf endete, bevor du antworten konntest.",

  // The password fields shared by Settings and onboarding.
  fields: {
    currentLabel: "Aktuelles Passwort",
    newLabel: "Neues Passwort",
    repeatLabel: "Passwort wiederholen",
    showPassword: "Passwort anzeigen",
    mismatch: "Die beiden Passwörter stimmen nicht überein.",
    same: "Wähle ein anderes Passwort als das aktuelle.",
    strengthTitle: "Passwortstärke",
    strengthLabel: (level: "weak" | "fair" | "good" | "strong") =>
      `Passwortstärke: ${STRENGTH[level]}`,
    strengthHint: (level: "weak" | "fair" | "good" | "strong") => {
      switch (level) {
        case "weak":
          return "Schwach. Verwende 12 oder mehr Zeichen; ein paar unzusammenhängende Wörter funktionieren gut.";
        case "fair":
          return "Mittel. Füge ein weiteres Wort hinzu, um es stärker zu machen.";
        case "good":
          return "Gut.";
        case "strong":
          return "Stark.";
      }
    },
    forgotTitle: "Es gibt kein Zurücksetzen",
    forgot:
      "Wenn du es vergisst, brauchst du deine Wiederherstellungswörter. Yappers kann es nicht zurücksetzen.",
    deviceOnly: "Schützt nur dieses Gerät.",
  },

  // Settings > Privacy > App password.
  settings: {
    groupTitle: "App-Passwort",
    groupDescriptionOffMobile: "Frage beim Start von Yappers nach einem Passwort.",
    groupDescriptionOnMobile: "Yappers fragt beim Start nach dem Passwort.",
    protectsMobile: "Hält andere auf diesem Gerät fern. Kann ein gehacktes Gerät nicht schützen.",
    removeDescriptionMobile: "Yappers fragt nicht mehr nach einem Passwort.",
    removeConfirmDescriptionMobile: "Jeder, der dieses Gerät benutzt, kann Yappers öffnen.",
    idleDescriptionMobile: "Sperrt nach dieser Zeit ohne Nutzung, nie während eines Anrufs oder Streams.",
    groupDescriptionOff:
      "Frage beim Start nach einem Passwort. Sperre jederzeit mit Strg+L.",
    groupDescriptionOn:
      "Fragt beim Start nach dem Passwort. Sperre jederzeit mit Strg+L.",
    protects:
      "Hält Personen an deinem Computer fern, aber nicht jemanden, der deine Anmeldung übernimmt.",
    setAction: "Passwort festlegen",
    setDone: "Passwort festgelegt.",
    changeTitle: "Passwort ändern",
    changeAction: "Passwort ändern",
    changeDone: "Passwort geändert.",
    removeTitle: "Passwort entfernen",
    removeDescription:
      "Yappers fragt nicht mehr nach einem Passwort.",
    removeAction: "Passwort entfernen",
    removeDone: "Passwort entfernt.",
    removeConfirmTitle: "Das App-Passwort entfernen?",
    removeConfirmDescription:
      "Jeder, der diesen Computer benutzt, kann Yappers öffnen.",
    removeConfirmAction: "Passwort entfernen",
    removeConfirmDeadhand: (triggers: readonly ("panic" | "duress" | "inactivity")[]): string =>
      `Es schaltet auch ${nameList(triggers.map((trigger) => TRIGGER_NAMES[trigger]))} aus; sie brauchen das Passwort.`,
    removeChanged: "Das App-Passwort hat sich geändert, während du entschieden hast. Nichts wurde entfernt.",
    staleForm: "Das App-Passwort hat sich inzwischen geändert. Nichts wurde geändert.",
    lockNowAction: "Jetzt sperren",
    idleLabel: "Automatisch sperren",
    idleDescription:
      "Nach dieser Zeit ohne Maus- oder Tastaturnutzung, nie während eines Anrufs oder Streams.",
    idleOption: (minutes: number): string => {
      if (minutes === 0) return "Nie";
      if (minutes === 60) return "Nach 1 Stunde";
      const plural = new Intl.PluralRules("de-DE").select(minutes);
      return plural === "one" ? "Nach 1 Minute" : `Nach ${minutes} Minuten`;
    },
    idleSaveFailed: "Diese Wahl konnte nicht gespeichert werden. Sie gilt, bis Yappers neu startet.",
  },

  // Settings > Privacy > Lock: the three switches and their password check (phone; desktop shows
  // the first only).
  lockGroup: {
    title: "Sperre",
    askOnOpen: "Passwort zum Öffnen verlangen",
    biometric: "Fingerabdruck oder Gesicht verwenden",
    callsRequireUnlock: "Zum Annehmen von Anrufen entsperren",
    reauthTitle: "Gib dein App-Passwort ein",
    reauthAction: "Bestätigen",
    passwordLabel: "App-Passwort",
    needPassword: "Aktiviere zuerst „Passwort zum Öffnen verlangen“.",
    wrong: "Falsches Passwort. Nichts wurde geändert.",
    throttled: "Zu viele Versuche. Versuche es später erneut.",
    failed: "Das konnte nicht geändert werden. Versuche es erneut.",
    biometricOn: "Entsperren per Fingerabdruck ist an.",
    biometricOff: "Entsperren per Fingerabdruck ist aus.",
    biometricCancelled: "Nichts wurde geändert.",
    biometricChanged: "Die Fingerabdrücke auf diesem Telefon haben sich geändert. Gib dein App-Passwort ein und aktiviere es erneut.",
    biometricLockout: "Zu viele Versuche. Gib dein App-Passwort ein.",
    callsOn: "Anrufe verlangen die Entsperrung des Telefons.",
    callsOff: "Anrufe können auf dem Sperrbildschirm angenommen werden.",
    promptTitle: "Yappers entsperren",
    promptUsePassword: "App-Passwort verwenden",
    unlockWithBiometric: "Fingerabdruck verwenden",
  },

  // Onboarding's optional password step (create and import).
  onboarding: {
    title: "Mit einem Passwort schützen",
    lead: "Optional. Yappers fragt beim Start danach und wenn du es sperrst.",
    laterNote: "Du kannst es später unter Einstellungen > Privatsphäre festlegen, ändern oder entfernen.",
    skip: "Vorerst überspringen",
    emptyHint: "Gib ein Passwort ein oder wähle Vorerst überspringen.",
  },
} as const;
