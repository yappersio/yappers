import { commandErrorMessage } from "../../commandErrors";
// Startup and account recovery (design-system 10.14).
export const recoveryMessages = {
  showWords: "Wiederherstellungswörter anzeigen",
  showWordsWarning: "Wer diese Wörter sieht, kann dein Konto übernehmen. Stelle sicher, dass niemand zusieht, und mach keinen Screenshot.",
  showWordsDone: "Fertig",
  showWordsWrongPassword: "Falsches Passwort. Versuche es erneut.",
  showWordsWait: "Warte einen Moment, bevor du dein Passwort erneut versuchst.",
  showWordsUnavailable: "Wiederherstellungswörter liegen auf deinen Admin-Geräten.",
  showWordsFailed: "Wiederherstellungswörter konnten nicht angezeigt werden. Versuche es erneut.",
  startupSchemaTitle: "Nicht unterstützte Datenversion",
  startupStoreTitle: "Lokale Daten konnten nicht gelesen werden",
  startupBackendTitle: "Yappers antwortet nicht",
  // A start whose local data did not open (R-DESK-3): a title and a line per failure code.
  startupIoTitle: "Datenordner nicht erreichbar",
  startupIoDetail:
    "Prüfe, ob ein Programm wie ein Virenscanner den Ordner blockiert.",
  startupBusyTitle: "Ein anderes Programm verwendet deine Daten",
  startupBusyDetail:
    "Schließe das Programm, das den Datenordner von Yappers geöffnet hat, und versuche es dann erneut. Es wurde nichts geändert.",
  startupDiskFullTitle: "Die Festplatte ist voll",
  startupDiskFullDetail: "Schaffe etwas Platz und versuche es dann erneut. Es wurde nichts geändert.",
  startupCorruptTitle: "Deine lokalen Daten sind beschädigt",
  startupCorruptDetail: "Versuche es erneut. Wenn es weiter fehlschlägt, stelle deine Daten wieder her.",
  startupPairingTitle: "Die Kopplung konnte nicht fortgesetzt werden",
  startupPairingDetail:
    "Eine unvollendete Gerätekopplung konnte nicht gelesen werden. Versuche es erneut oder speichere die Protokolle.",
  startupOpenTitle: "Deine Daten konnten nicht geöffnet werden",
  startupOpenDetail: "Versuche es erneut. Wenn es weiter fehlschlägt, stelle deine Daten wieder her.",
  startupKeystoreTitle: "Entsperre deinen Schlüsselbund",
  startupKeystoreDetail:
    "Yappers kann deinen Geräteschlüssel nicht lesen, weil der Systemschlüsselbund abgelehnt hat oder nicht verfügbar ist. Entsperre ihn (oder schließe die Android-Keystore-Einrichtung ab) und versuche es erneut.",
  startupKeystorePersistentTitle: "Dein Schlüsselbund lehnt weiter ab",
  startupKeystorePersistentDetail:
    "Der Schlüsselbund hat mehrmals abgelehnt, daher kann Yappers deinen Geräteschlüssel nicht lesen. Entsperre ihn und versuche es erneut. Ein Neuanfang legt deine alten Daten beiseite.",
  startupNewerAppTitle: "Aktualisiere zuerst Yappers",
  startupNewerAppDetail: "Eine neuere Yappers-Version hat diese Daten geschrieben. Aktualisiere die App, um sie zu öffnen.",
  startupWipeTitle: "Schließe zuerst die Bereinigung ab",
  startupWipeDetail: "Nichts öffnet, bis das unvollendete Löschen abgeschlossen ist. Versuche es erneut, um fortzufahren.",
  startupFreshUnavailableTitle: "Ein Neuanfang ist nicht verfügbar",
  startupFreshUnavailableDetail:
    "Dieser Fehler kann von diesem Bildschirm aus nicht beiseitegelegt werden. Versuche es erneut oder aktualisiere Yappers.",
  startupFreshFailedTitle: "Deine Daten wurden nicht verschoben",
  startupFreshFailedDetail:
    "Der Datenordner konnte nicht beiseitegelegt werden, daher wurde nichts geändert. Schließe andere Apps, die ihn verwenden, und versuche es erneut.",
  recoverData: "Daten wiederherstellen",
  recoverDataDetail:
    "Wir legen die beschädigten Daten beiseite, starten sauber und holen zurück, was gelesen werden kann. Nichts wird gelöscht.",
  recoverNewerConfirmTitle: "Daten aus einer neueren Version wiederherstellen?",
  recoverNewerConfirmDetail:
    "Diese Daten wurden von einer neueren Yappers-Version geschrieben. Beim Wiederherstellen werden sie beiseitegelegt; nichts wird gelöscht. Diese Version holt nur zurück, was sie lesen kann. Die App zu aktualisieren ist die bessere Wahl.",
  recoverNewerConfirm: "Beiseitelegen und wiederherstellen",
  recoverDataFailed: (code: string): string =>
    commandErrorMessage("de", code, "recovery.recoverDataFailed"),
  exportData: "Meine Daten exportieren",
  exportDataHint: "Dein Datenträger könnte defekt sein. Kopiere deine Daten zuerst auf ein anderes Laufwerk oder einen USB-Stick und versuche es dann erneut.",
  exportDataDone: (destination: string) => `Nach ${destination} kopiert.`,
  exportDataPartial: (destination: string, failed: number) => `Nach ${destination} kopiert. ${failed} Dateien ließen sich nicht lesen und fehlen.`,
  exportDataFailed: (code: string): string =>
    commandErrorMessage("de", code, "recovery.exportDataFailed"),
  freshStart: "Neu anfangen",
  freshStartTitle: "Deine Daten beiseitelegen?",
  freshStartDetail:
    "Deine alten Daten bleiben beiseite und Yappers startet leer.",
  freshStartConfirm: "Verschieben und neu starten",
  freshStartWarningContinue: "Weiter",
  freshStartNewerWarningTitle: "Trotzdem neu anfangen?",
  freshStartNewerWarningDetail:
    "Aktualisiere Yappers zuerst, wenn du kannst. Ein Neuanfang legt diese Daten beiseite; nichts wird gelöscht.",
  freshStartKeystoreWarningTitle: "Ohne deinen Schlüsselbund neu anfangen?",
  freshStartKeystoreWarningDetail:
    "Der Schlüsselbund hat mehrmals abgelehnt. Ein Neuanfang legt deine alten Daten beiseite.",
  freshStartWord: "neu anfangen",
  freshStartTypePrompt: (word: string) => `Tippe ${word}, um fortzufahren.`,
  freshStartFailed: (code: string): string => commandErrorMessage("de", code, "recovery.freshStartFailed"),
  accountRequired: "Dieses Gerät braucht eine Wiederherstellung",
  accountDetail: "Dein Konto kann auf diesem Gerät gerade nicht verwendet werden.",
  normalActionsBlocked:
    "Nachrichten, Spaces und Geräte sind bis dahin nicht verfügbar.",
  refresh: "Aktualisieren",
  refreshFailed: "Der Kontostatus konnte nicht aktualisiert werden.",
  restoreAddBackup: "Backup-Datei hinzufügen",
  restoreBackupAdded: "Backup hinzugefügt. Es kommt mit deinem Konto zurück; sonst ist nichts zu tun.",
  restoreBackupFailed: (code: string) => commandErrorMessage("de", code, "recovery.restoreBackupFailed"),
  restoreBackupNewestDefault: "Das neueste Backup wird verwendet. Ältere Dateien brauchen deine Zustimmung.",
  restoreBackupNewestKept: "Das neueste geprüfte Backup wurde für diese Wiederherstellung behalten.",
  restoreBackupOlderTitle: "Diese ältere Backup-Datei verwenden?",
  restoreBackupOlderDetail: "Es gibt ein neueres Backup. Bei diesem fehlen möglicherweise aktuelle Änderungen.",
  restoreBackupUseOlder: "Ältere Datei verwenden",
  restoreBackupKeepNewest: "Neuestes Backup behalten",
  restoreBackupDateUnknown: "Datum nicht verfügbar",
  restoreBackupFileDetail: (name: string, date: string) => `${name} (Datei geändert ${date})`,
  restoreBackupWarning: "Keine Garantie. Exportiere zur Sicherheit eine Kopie oder koppele ein anderes Gerät.",
  restoreTitle: "Dein Konto kommt zurück",
  restorePhasePending: "Deine Geräte werden gesucht",
  restorePhaseFetching: "Deine Nachrichten und Spaces kommen zurück",
  restorePhaseAuthorizing: "Dieses Gerät wird autorisiert",
  restorePhaseActivating: "Dein Konto wird fertiggestellt",
  restoreStartingEmpty: "Dein Konto startet leer",
  restoreWaitingForFriend: "Warten auf dein Konto, dann wird dein Freund gefragt",
  restoreIncomplete: "Wiederherstellung unvollständig",
  restoreRetrying: "Automatischer neuer Versuch.",
  restorePaused: "Die Wiederherstellung ist pausiert.",
  // Dropping a restore that installed nothing: wrong words, or history nobody answered.
  startOver: "Neu beginnen",
  startOverHint: "Wenn die Wiederherstellungswörter falsch sein könnten, beginne neu und gib sie erneut ein.",
  startOverTitle: "Wiederherstellung neu beginnen?",
  startOverDetail:
    "Dieses Gerät vergisst die eingegebenen Wiederherstellungswörter. An deinem Konto ändert sich nichts.",
  startOverFailed: (code: string): string => commandErrorMessage("de", code, "recovery.startOverFailed"),
  mailboxRecoveryRetrying: "Einige Daten sind noch unterwegs. Neuer Versuch läuft.",
  mailboxRecoveryIncomplete: "Einige Daten sind noch unterwegs",
  restoreReason: (reason: string | null): string => commandErrorMessage("de", reason === null ? "account_restore_pending" : "account_restore_" + reason, "recovery.restoreReason"),
  // The recovery words' Copy and Save (test round 1, J).
  wordsCopy: "Kopieren",
  wordsCopyLabel: "Wiederherstellungswörter kopieren",
  wordsCopied: "Kopiert",
  wordsSave: "Speichern",
  wordsSaveLabel: "Wiederherstellungswörter in einer Datei speichern",
  wordsCopiedNote:
    "Kopiert. In 60 Sekunden aus der Zwischenablage gelöscht; der Verlauf der Zwischenablage kann sie behalten.",
  wordsCopyFailed: "Die Wörter konnten nicht kopiert werden. Markiere sie und kopiere sie selbst.",
  wordsSaved: (destination: string) => `Gespeichert unter ${destination}. Bewahre die Datei offline auf.`,
  wordsSaveFailed: (code: string): string => commandErrorMessage("de", code, "recovery.wordsSaveFailed"),
  wordsFileHeader:
    "Wiederherstellungswörter für Yappers. Bewahre diese Datei sicher auf und teile sie nie: Wer diese Wörter hat, kann dein Konto übernehmen.",
} as const;
