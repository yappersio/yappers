import { commandErrorMessage } from "../../commandErrors";
import type { PairingFailure } from "../../../bridge/backend";


export const onboardingMessages = {
  refreshPairing: "Aktualisieren",
  pairingRefreshed: "Ein neuer Kopplungscode wurde gestartet.",
  pairingOldCodeEnded: "Der alte funktioniert nicht mehr.",
  // The pre-product frame and the stepper (design-system 10.13).
  progressLabel: "Fortschritt der Einrichtung",
  stepChatMode: "Chat-Modus",
  stepPermissions: "Berechtigungen",
  stepConnectionPrivacy: "Verbindung",
  stepExperience: "Erlebnis",
  stepAccount: "Konto",
  stepPassword: "Passwort",
  stepBackup: "Backup",
  stepProfile: "Profil",
  stepReady: "Bereit",
  stepImport: "Import",
  stepPair: "Koppeln",
  // Pick your experience (10.13.1).
  experienceTitle: "Wähle dein Erlebnis",
  experienceSubtitle: "Du kannst deinen Look in den Einstellungen ändern.",
  continue: "Weiter",
  // Permissions (phone only, decision 2026-10-25): asked once here, before the first call or message.
  permissionsTitle: "Erlaube Mikrofon und Benachrichtigungen",
  permissionsLead: "Anrufe und Sprachräume brauchen das Mikrofon, und Benachrichtigungen bringen neue Nachrichten. Du kannst beides später in den Einstellungen ändern.",
  permissionMicrophone: "Mikrofon",
  permissionMicrophoneHint: "Für Anrufe und Sprachräume",
  permissionNotifications: "Benachrichtigungen",
  permissionNotificationsHint: "Für Nachrichten, während Yappers geschlossen ist",
  permissionFullScreen: "Anrufe auf dem Sperrbildschirm",
  permissionFullScreenHint: "Ermöglicht Anrufe auf dem Sperrbildschirm",
  permissionAllow: "Erlauben",
  permissionAllowed: "Erlaubt",
  permissionOpenSettings: "Einstellungen öffnen",
  // Entry (10.13.2).
  welcomeTitle: "Willkommen bei Yappers",
  welcomeLead: "Starte neu oder bring dein Konto auf dieses Gerät.",
  backToExperience: "Zurück zu den Erlebnissen",
  createAccount: "Konto erstellen",
  createTitle: "Ich bin neu bei Yappers",
  createDescription:
    "Erstelle ein Konto und speichere seine 12 Wiederherstellungswörter.",
  existingTitle: "Ich habe ein Konto",
  existingDescription: "Bring dein Konto auf dieses Gerät.",
  importWithSeed: "Wörter eingeben",
  pairThisDevice: "Anderes Gerät koppeln",
  preparing: "Wird vorbereitet",
  entryFailed: "Das hat nicht geklappt",
  // Create and backup (10.13.3).
  backupTitle: "Deine Wiederherstellungswörter",
  backupWarningTitle: "Halte diese Wörter geheim",
  backupWarningBody:
    "Die Wörter sind dein einziges Backup, und wer sie hat, besitzt dein Konto.",
  seedWords: "Wiederherstellungswörter",
  hideWords: "Wörter ausblenden",
  hideWordsShort: "Ausblenden",
  showWordsShort: "Anzeigen",
  backedUp: "Ich habe sie aufgeschrieben",
  returnToWords: "Zurück zu den Wörtern",
  verifyTitle: "Prüfe dein Backup",
  verifyDetail: "Tippe die Wörter an diesen Positionen aus deiner Liste ein.",
  wordPosition: (position: number) => `Wort ${position}`,
  wordCheckPlaceholder: "Wort eingeben",
  wordCheckHelp: "Tippe jedes Wort genau so ein, wie es auf deiner Liste steht.",
  showWord: "Wort anzeigen",
  verifying: "Wird geprüft",
  backupOpening: "Deine Wiederherstellungswörter werden geöffnet…",
  backupResumeFailed: "Deine Wörter konnten nicht erneut geöffnet werden",
  // Import (10.13.4).
  importTitle: "Mit Wiederherstellungswörtern importieren",
  importSecurityNote:
    "Stellt dein Konto und den Admin-Zugriff wieder her. Nachrichten sind nicht enthalten.",
  importSpacesNote:
    "Spaces kehren zurück, wenn deine anderen Geräte synchronisieren, oder über den Einladungslink eines Mitglieds.",
  importSourceTitle: "Wo sind deine Daten?",
  importSourceLead:
    "Deine Wörter bringen das Konto zurück; wähle, woher Nachrichten, Spaces und Einstellungen kommen.",
  importSourceDevice: "Ein anderes Gerät ist online",
  importSourceDeviceHint: "Synchronisiere von einem Gerät, das bereits bei diesem Konto angemeldet ist.",
  importSourceFriend: "Ein vertrauenswürdiger Freund hat ein Backup",
  importSourceFriendHint: "Frage den Freund, der eine verschlüsselte Kopie deines Kontos aufbewahrt.",
  importSourceFile: "Ich habe eine Backup-Datei",
  importSourceFileHint: "Öffne die Datei, die du aus Yappers exportiert hast.",
  importSourceEmpty: "Leer starten",
  importSourceEmptyHint: "Gib das Konto jetzt ein; deine Geräte und die Kopie eines Freundes synchronisieren später.",
  seedWordLabel: (position: number) => `Wort ${position}`,
  seedPasteHint: "Füge eine ganze Wortfolge ein oder tippe jedes Wort.",
  seedLengthLabel: "Anzahl der Wörter",
  seedLengthOption: (count: number) => `${count} Wörter`,
  seedWordCount: (count: number) => `${count} von 12 oder 24 Wörtern`,
  seedWordCountRequirement: "Gib genau 12 oder 24 Wiederherstellungswörter ein.",
  seedWordStructureRequirement: "Verwende englische Wörter ohne Zahlen oder Satzzeichen.",
  showSeedWords: "Wörter anzeigen",
  clearSeedWords: "Leeren",
  clearSeedConfirmTitle: "Eingegebene Wörter löschen?",
  clearSeedConfirmBody: "Jedes Wort, das du auf diesem Bildschirm eingegeben hast, wird entfernt.",
  clearSeedConfirmAction: "Wörter löschen",
  leaveImportConfirmTitle: "Zurückgehen und die Wörter löschen?",
  leaveImportConfirmBody: "Jedes Wort, das du auf diesem Bildschirm eingegeben hast, wird beim Verlassen entfernt.",
  leaveImportConfirmAction: "Zurück",
  importing: "Wird importiert",
  import: "Importieren",
  // Profile setup (10.13.6).
  profileSetupTitle: "Richte dein Profil ein",
  profileSetupLead: "Füge den Namen hinzu, den andere sehen. Foto, Über mich und Status sind optional.",
  profilePreviewName: "Dein Anzeigename",
  displayName: "Anzeigename",
  displayNamePlaceholder: "Dein Name oder ein Spitzname",
  displayNameHelp: "Personen, die du hinzufügst, sehen diesen Namen. Du kannst ihn später ändern.",
  displayNameRequired: "Füge einen Namen hinzu, um fortzufahren.",
  displayNameCount: (count: number, limit: number) => `${count}/${limit}`,
  about: "Über mich",
  aboutPlaceholder: "Eine Zeile über dich",
  aboutHelp: "Optional. Deine angenommenen Kontakte sehen sie.",
  profileStatus: "Profilstatus",
  profileStatusPlaceholder: "Verfügbar, beschäftigt oder eigener",
  profileStatusHelp: "Wähle einen aus oder tippe deinen eigenen (bis 15 Zeichen).",
  profileStatusOptions: "Profilstatus-Optionen öffnen",
  profileStatusTemplates: ["Verfügbar", "Beschäftigt", "Fokussiert", "Abwesend"],
  profileStatusSuggested: "Vorgeschlagen",
  profileStatusCustom: "Eigener",
  profileStatusClear: "Status löschen",
  profileStatusUseCustom: (value: string) => `„${value}“ verwenden`,
  profileStatusOptionCount: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return `${count} ${plural === "one" ? "Option" : "Optionen"} verfügbar`;
  },
  profileStatusChooseCustom: "Wähle vor dem Speichern den eigenen Status aus der Liste.",
  profileStatusCount: (count: number, limit: number) => `${count} / ${limit} Zeichen`,
  profilePrivacy:
    "Dein Name kann von jedem gesehen werden. Über mich und Status sind nur für Freunde.",
  saveProfile: "Profil speichern",
  // Finalization and the handoff (10.13.7).
  finalizationTitle: "Dein Yappers ist bereit",
  finalizationDetail: "Auf diesem Gerät geprüft.",
  finalizationIdentity: "Identität",
  finalizationIdentityReady: "Kontoidentität ist bereit",
  finalizationDevice: "Dieses Gerät",
  finalizationDeviceSecured: "Dieses Gerät ist bereit",
  finalizationDeviceAttention: "Dieses Gerät braucht Aufmerksamkeit",
  finalizationStorage: "Lokaler Speicher",
  finalizationStorageReady: "Der Speicher ist bereit",
  finalizationStorageDegraded: "Der Speicher braucht Aufmerksamkeit",
  finalizationStorageUnavailable: "Der Speicher ist nicht verfügbar",
  finalizationNetwork: "Netzwerk",
  finalizationNetworkUnconfigured: "Netzwerk nicht eingerichtet",
  finalizationNetworkWaiting: "Netzwerk wartet auf das Konto",
  finalizationNetworkStarting: "Netzwerk startet",
  finalizationNetworkReady: "Netzwerk ist bereit",
  finalizationNetworkError: "Netzwerk hat einen Fehler gemeldet",
  finalizationNetworkStopped: "Netzwerk ist gestoppt",
  finalizationNetworkNonBlocking: "Yappers funktioniert offline, du musst also nicht warten.",
  finalizationPreparing: "Dein Konto wird geöffnet…",
  finalizationContinue: "Yappers betreten",
  handoffFrom: "Willkommen",
  handoffTo: "Start",
  // Pairing, the joiner side (10.13.5).
  deviceNameLabel: "Dieses Gerät benennen",
  pairDeviceHeading: "Dieses Gerät koppeln",
  pairDeviceDetail:
    "Öffne auf deinem anderen Gerät Geräte und wähle Gerät koppeln. Ein Telefon scannt diesen QR-Code; ein Computer tippt den Kurzcode ein.",
  scanCodeStep: "Zeige einen Code auf deinem anderen Gerät (Geräte, Gerät koppeln, Stattdessen einen Code anzeigen) und scanne ihn dann oder tippe seinen Kurzcode hier ein.",
  codeConnectingStep: "Dein anderes Gerät wird über seinen Code erreicht. Halte den Code dort geöffnet.",
  enterOtherCode: "Gib einen Code von deinem anderen Gerät ein",
  enterOtherCodeHint: "Seinen Kurzcode (XXXXX-XXXXX) oder seinen langen Code.",
  showCodeInstead: "Stattdessen einen Code anzeigen",
  reachingOtherDevice: "Dein anderes Gerät wird erreicht…",
  pairingQrCode: "QR-Code für die Gerätekopplung",
  comparisonTitle: "Prüfe die Wörter",
  comparisonJoinerStep: "Dein anderes Gerät zeigt vier Wörter. Fahre nur fort, wenn sie gleich sind.",
  comparisonJoinerAccount: "Beitritt",
  comparisonNoName: "Kein Name festgelegt",
  comparisonMatch: "Gleich",
  comparisonMismatch: "Verschieden",
  comparisonJoinerConfirmed: "Bestätige jetzt auf deinem anderen Gerät.",
  comparisonWhy: "Warum Wörter?",
  comparisonWhyBody:
    "Übereinstimmende Wörter bedeuten, dass deine beiden Geräte miteinander sprechen, nicht mit jemandem, der deinen Code kopiert hat. Keine Wörter auf dem anderen Gerät? Wähle „Wörter stimmen nicht überein“.",
  pairingCode: "Kopplungscode",
  copyPairingCode: "Kopieren",
  pairingCodeCopied: "Kopiert",
  pairingCodeCopyFailed: "Der Kopplungscode konnte nicht kopiert werden.",
  expiresIn: (countdown: string) => `Läuft ab in ${countdown}`,
  pairingExpiryAnnouncement: (
    threshold: "one_minute" | "thirty_seconds" | "ten_seconds" | "expired",
  ): string => {
    switch (threshold) {
      case "one_minute":
        return "Der Kopplungscode läuft in weniger als einer Minute ab.";
      case "thirty_seconds":
        return "Der Kopplungscode läuft in weniger als 30 Sekunden ab.";
      case "ten_seconds":
        return "Der Kopplungscode läuft in weniger als 10 Sekunden ab.";
      case "expired":
        return "Der Kopplungscode ist abgelaufen.";
    }
  },
  codeExpired: "Dieser Code ist abgelaufen",
  accountSyncing: "Abgleich mit deinem Gerät",
  accountSyncingDetail:
    "Dein Profil und deine Freunde kommen von deinem anderen Gerät.",
  devicePreparing: "Wird installiert",
  devicePreparingDetail: "Dieses Gerät wird sicher eingerichtet.",
  pairingCancelling: "Kopplung wird abgebrochen",
  pairingCancellingDetail: "Diese Kopplung wird bereinigt.",
  pairingInterrupted: "Die Kopplung wurde unterbrochen",
  pairingDiscardDetail: "Verwirf diese unvollendete Kopplung, bevor du neu beginnst.",
  discardPairing: "Kopplung verwerfen",
  retryPairingDiscard: "Bereinigung erneut versuchen",
  pauseSync: "Sync pausieren",
  resumeSync: "Sync fortsetzen",
  historyUnavailable: "Bring eines deiner anderen Geräte online, um den Kontoverlauf abzurufen.",
  pairingApprovalReceived: "Bestätigung erhalten. Lass das andere Gerät eingeschaltet und setze den Sync hier fort.",
  pairingApprovalUnconfirmed: "Dieses Gerät hat die Bestätigung noch nicht erhalten. Setze fort, wenn das andere Gerät bestätigt hat, oder kehre zur Einrichtung zurück und koppele erneut.",
  pairingReturnTitle: "Zur Einrichtung zurückkehren?",
  pairingReturnDetail: "Die unvollständige Kopplung und ihre Schlüssel werden von diesem Gerät entfernt. Die Daten auf deinen anderen Geräten bleiben erhalten. Falls dieses Gerät dort noch aufgeführt ist, entferne es vor der erneuten Kopplung.",
  pairingReturnToSetup: "Zurück zur Einrichtung",
  syncCanResume: "Der Sync kann dort fortsetzen, wo er aufgehört hat.",
  resume: "Fortsetzen",
  retry: "Erneut versuchen",
  diagnosticCode: (code: string) => `Diagnosecode: ${code}`,
  failureTitle: (reason: PairingFailure): string => {
    switch (reason) {
      case "timed_out":
        return "Zeitüberschreitung bei der Kopplung";
      case "source_unavailable":
        return "Anderes Gerät nicht gefunden";
      case "device_limit":
        return "Gerätelimit erreicht";
      case "words_mismatch":
      case "words_rejected":
      case "words_timed_out":
      case "invitation_ended":
      case "invitation_expired":
      case "invitation_unreachable":
        return "Kopplung gestoppt";
      case "keystore_unavailable":
        return "Dieses Gerät kann seine Schlüssel nicht speichern";
      case "interrupted":
        return "Kopplung wurde unterbrochen";
      case "withdrawn":
        return "Kopplung widerrufen";
      case "sync_refused":
        return "Sync nicht abgeschlossen";
      case "failed":
        return "Kopplung konnte nicht abgeschlossen werden";
    }
  },
  failureDetail: (reason: PairingFailure): string =>
    reason === "withdrawn"
      ? "Das andere Gerät meldet, dass dieses Gerät entfernt oder die Kopplung widerrufen wurde. Kehre zur Einrichtung zurück, um es erneut zu koppeln."
      : reason === "sync_refused"
        ? "Ein Teil deines Kontos wurde nicht synchronisiert. Halte beide Geräte mit dem neuesten Yappers geöffnet und setze dann fort."
        : commandErrorMessage("de", "pairing_" + reason, "onboarding.failureDetail"),
  error: (code: string): string => commandErrorMessage("de", code, "onboarding.error"),
} as const;
