import { commandErrorMessage } from "../../commandErrors";
// Catalog for the settings page's mailbox section (plan slice M07i, owner
// decision 58): which mailbox the account's HubCard names, what is in use
// now and why it differs from the choice, the refusals a change meets, and
// the test of a pasted route (test round 1, T39).

import type {
  MailboxTestError,
} from "../../../bridge/mailboxSettingsBridge";
import type { MailboxRouteTextError } from "../../../features/settings/mailboxSettingsModel";

export const mailboxMessages = {
  setupStatus: "Einrichtung",
  setUp: "Einrichten",
  deliveryHealth: "Offline-Zustellung",
  health: {
    unknown: "Noch nicht geprüft",
    healthy: "Verfügbar",
    degraded: "Die Zustellung kann länger dauern",
    unavailable: "Gerade nicht verfügbar",
  },
  signup: {
    label: "Dein Briefkasten wird eingerichtet",
    progress: "Dein Briefkasten wird eingerichtet… Die erste Verbindung kann etwas länger dauern, während dein Gerät eine kleine Sicherheitsprüfung durchführt.",
    busy: "Der Briefkasten ist ausgelastet, das kann eine Minute dauern.",
  },
  section: "Briefkasten",
  title: "Briefkasten",
  description:
    "Bewahrt Nachrichten auf, während Yappers geschlossen ist.",
  choicesLabel: "Wähle deinen Briefkasten",
  operator: "Yappers-Briefkasten",
  recommended: "Empfohlen",
  custom: "Ein eigener Briefkasten",
  routeLabel: "Briefkasten-Konfiguration (JSON)",
  routeError: (error: MailboxRouteTextError): string => {
    switch (error) {
      case "empty":
        return "Füge zuerst die Briefkasten-Route ein.";
      case "too_large":
        return "Diese Route ist zu groß für eine Briefkasten-Route.";
      case "not_json":
        return "Das ist kein gültiges JSON. Füge die Route genau so ein, wie du sie erhalten hast.";
      case "shape":
        return "Das ist keine Briefkasten-Route. Füge die Datei unverändert ein.";
    }
  },
  test: "Testen",
  testing: "Wird getestet…",
  answered: (time: string) => `Der Briefkasten hat in ${time} ms geantwortet.`,
  testFailed: (error: MailboxTestError, code?: string): string => commandErrorMessage("de", code ?? "mailbox_test_" + error, "mailbox.testFailed"),
  checking: "Briefkasten-Konfiguration wird angewendet…",
  apply: "Anwenden",
  applied: "Briefkasteneinstellungen angewendet.",
  notSetUp: "Noch nicht eingerichtet",
  setupPending: "Die Briefkasteneinrichtung wurde nicht abgeschlossen. Halte die App online, um es erneut zu versuchen.",
  loadError: "Briefkasteneinstellungen konnten nicht geladen werden.",
  refusal: (code: string, graceEnds: string | null): string => commandErrorMessage("de", code, "mailbox.refusal", graceEnds),
  switch: {
    advanced: "Erweitert",
    change: "Briefkasten ändern",
    account: "Deine Konto-ID",
    copy: "Konto-ID kopieren",
    copied: "Konto-ID kopiert",
    choices: "Verwenden",
    operator: "Yappers-Briefkästen",
    custom: "Mein Server",
    mixed: "Mein Server + ein Yappers-Briefkasten",
    recommend: "Empfohlen für einen Heimserver. Du entscheidest.",
    main: "Öffne dies auf deinem Hauptgerät, um deinen Briefkasten zu ändern.",
    route: "Serverlink oder Briefkasten-Konfiguration einfügen",
    check: "Briefkasten prüfen",
    checking: "Wird geprüft…",
    review: "Änderung prüfen",
    probe: "Die Prüfung kann eine Zuweisung und einen temporären verschlüsselten Test anlegen. Freunde werden nicht benachrichtigt.",
    labels: ["Serveridentität", "Serverantwort", "Konto erlaubt", "Konto akzeptiert", "Test gespeichert", "Test zurückgelesen"],
    passed: "Bestanden",
    failed: "Fehlgeschlagen",
    pending: "Nicht geprüft",
    checked: "Geprüft",
    invalid: "Füge den Link oder die Konfiguration eines Servers ein.",
    summary: "Deinen Freunden wird gesagt, dass sie neue Nachrichten in deinem neuen Briefkasten hinterlassen sollen. Deine Telefonbenachrichtigungen kommen über ihn. Ein falscher oder unzuverlässiger Briefkasten kann verhindern, dass Nachrichten dich erreichen. Wenn dein einziger Briefkasten ausfällt, warten die Nachrichten deiner Freunde, bis er wieder da ist oder ihr beide online seid.",
    phrase: "Ich weiß, was ich tue",
    prompt: "Gib den Satz ein, um diese Änderung zu bestätigen.",
    confirm: "Briefkastenänderung bestätigen",
    requested: "Änderung angefordert. Geräte, die offline sind, bleiben ausstehend.",
    error: "Die Änderung konnte nicht fortgesetzt werden. Prüfe den Briefkasten erneut.",
    devicesPending: "Geräte ausstehend. Öffne Yappers auf ihnen, um fortzufahren.",
    reasons: {
      account_not_allowed: "Dieser Briefkasten erlaubt dein Konto nicht. Füge deine Konto-ID zur Allowlist hinzu und prüfe dann erneut.",
      full: "Der Briefkasten ist voll.",
      identity: "Der Serverschlüssel passt nicht zu dieser Konfiguration.",
      check_failed: "Die Briefkastenprüfung ist fehlgeschlagen.",
      check_too_soon: "Warte eine Minute, bevor du diesen Briefkasten erneut prüfst.",
    },
    failures: ["Der Serverschlüssel passt nicht zu dieser Konfiguration.", "Der Briefkasten hat nicht geantwortet.", "Dieser Briefkasten erlaubt dein Konto nicht.", "Der Server hat eine Zuweisung für dein Konto abgelehnt.", "Der Briefkasten hat den Test nicht gespeichert.", "Der gespeicherte Test konnte nicht zurückgelesen werden."],
  },
} as const;
