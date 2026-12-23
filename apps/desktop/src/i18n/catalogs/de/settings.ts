import { commandErrorMessage } from "../../commandErrors";
import type { ContentResourceSettings } from "../../../bridge/backend";

export const settingsMessages = {
  exportLogs: "Protokolle exportieren",
  exportLogsDescription: "Aktuelle App-Protokolle zur Fehlersuche.",
  exportLogsAction: "ZIP speichern",
  logsExported: "Protokolle exportiert.",
  blockedPeople: "Blockierte Personen",
  tabGeneral: "Allgemein",
  tabPreviews: "Vorschauen",
  tabLockBackup: "Sperre & Backup",
  tabLooks: "Looks",
  tabSharing: "Teilen",
  tabData: "Daten",
  tabAlerts: "Hinweise",
  tabSounds: "Töne",
  tabServer: "Dein Server",
  tabLicences: "Lizenzen",
  tabLimits: "Limits",
  pokes: {
    title: "Anstupser",
    description: "Ein kleiner Anstupser unter Freunden, die gleichzeitig online sind.",
    toggle: "Anstupser empfangen",
    toggleDescription:
      "Freunde können dich dann anstupsen, während ihr beide online seid. Standardmäßig aus.",
    selfOffHint: "Aktiviere es, um Freunde anzustupsen, die es ebenfalls aktiviert haben.",
    failedTitle: "Speichern fehlgeschlagen.",
    failed: "Die Auswahl wurde nicht geändert. Versuch es erneut.",
  },
  downloadsTitle: "Downloads",
  downloadsDm: "Direktnachricht",
  downloadsRefresh: "Aktualisieren",
  downloadsEmpty: "Noch keine Dateien auf diesem Gerät.",
  downloadsPartial: "Einige Unterhaltungen konnten nicht gelesen werden. Aktualisiere, um es erneut zu versuchen.",
  downloadsSentByYou: "Von dir gesendet",
  downloadsRemove: "Entfernen",
  downloadsRemoveTitle: "Von diesem Gerät entfernen?",
  downloadsConfirm: "Andere können sie nicht mehr von dir herunterladen.",
  downloadsChanged: "Diese Datei oder deine Sitzung hat sich geändert. Aktualisiere und versuche es erneut.",
  downloadsRemoved: "Datei von diesem Gerät entfernt.",
  downloadsRemoveAll: "Alle entfernen",
  downloadsRemoveAllTitle: "Alle Dateien von diesem Gerät entfernen?",
  downloadsRemoveAllConfirm: "Von dir gesendete Dateien bleiben. Andere können den Rest nicht mehr von dir herunterladen.",
  downloadsRemovedAll: (removed: number, kept: number): string => {
    if (kept === 0) return `${removed} entfernt.`;
    const plural = new Intl.PluralRules("de-DE").select(kept);
    return `${removed} entfernt, ${kept} ${plural === "one" ? "bleibt" : "bleiben"} in Verwendung.`;
  },
  cacheTitle: "Cache",
  cacheEmpty: "Nichts zu leeren.",
  cacheClear: "Cache leeren",
  cacheConfirmTitle: "Den Cache leeren?",
  cacheConfirm: (size: string): string =>
    `Entfernt ${size} Space-Dateien anderer von diesem Gerät. Dateien aus Direktnachrichten und deine eigenen Uploads bleiben.`,
  cacheCleared: (size: string, kept: number): string => {
    if (kept === 0) return `${size} freigegeben.`;
    const plural = new Intl.PluralRules("de-DE").select(kept);
    return `${size} freigegeben, ${kept} ${plural === "one" ? "bleibt" : "bleiben"} in Verwendung.`;
  },
  cacheKeptReasons: (reasons: { otherOwner: number; mirrored: number; failed: number }): string =>
    `Behalten: ${[reasons.otherOwner > 0 ? `${reasons.otherOwner} von einem anderen Besitzer gehalten` : "", reasons.mirrored > 0 ? `${reasons.mirrored} in einem gespiegelten Space` : "", reasons.failed > 0 ? `${reasons.failed} konnten nicht entfernt werden` : ""].filter((part) => part !== "").join(", ")}.`,
  downloadsError: (code: string) =>
    code === "download_held"
      ? "Diese Datei wird gerade verwendet. Versuche es später erneut."
      : code === "download_sent_by_you"
        ? "Von dir gesendete Dateien bleiben auf diesem Gerät."
        : code === "download_changed"
          ? "Diese Datei oder deine Sitzung hat sich geändert. Aktualisiere und versuche es erneut."
          : "Der Dateivorgang konnte nicht abgeschlossen werden. Aktualisiere und versuche es erneut.",
  accountBackupImport: "Backup importieren",
  accountBackupImporting: "Wird importiert…",
  accountBackupImportConfirmTitle: "Eine Backup-Datei importieren?",
  accountBackupImportConfirm:
    "Führt Freunde, Spaces, Blockierungen und Profil zusammen. Einstellungen kommen aus dem Backup.",
  accountBackupImportConfirmLabel: "Datei auswählen",
  accountBackupImported: (contacts: number, spaces: number, blocks: number, waiting: number, failed: number) => {
    const plural = new Intl.PluralRules("de-DE");
    return `Backup importiert: ${contacts} ${plural.select(contacts) === "one" ? "Freund" : "Freunde"} wiederhergestellt, ${waiting} ${plural.select(waiting) === "one" ? "wartet" : "warten"} auf Freunde, ${failed} nicht bestätigt; ${spaces} ${plural.select(spaces) === "one" ? "Space" : "Spaces"}, ${blocks} ${plural.select(blocks) === "one" ? "Blockierung" : "Blockierungen"}.`;
  },
  accountBackupImportLeft: "Einige Einträge erscheinen, sobald deine Freunde oder Geräte synchronisieren.",
  accountBackupImportOlder:
    "Diese Kopie ist älter als dein neuestes Backup, daher wurden deine Einstellungen behalten.",
  accountBackupSettingsSkipped: "Einige Einstellungen wurden nicht angewendet. Lege sie erneut in den Einstellungen fest.",
  accountBackupImportRestart: "Neu starten, um anzuwenden",
  accountBackupImportFailed: (code: string) =>
    commandErrorMessage("de", code, "settings.accountBackupImportFailed"),
  accountBackupPendingImport: "Ein Backup-Import wartet auf den Abschluss.",
  accountBackupFinishImport: "Import abschließen",
  accountBackupDiscardSkipped: "Eine frühere Sicherung und ihre Nachrichten warten noch. Schließe den Import ab, um sie zu behalten, oder verwirf die gespeicherte Kopie und importiere die neue Datei.",
  accountBackupReplaceSkipped: "Verwerfen und neue Datei importieren",
  accountBackupPartialHistory: (entries: number, imported: number, refused: number) =>
    `Der Nachrichtenverlauf ist unvollständig. ${entries} Einträge geprüft, ${imported} hinzugefügt und ${refused} übersprungen. Du kannst den Import erneut versuchen.`,
  accountBackupDiscardHistory: "Ausstehende Kopie verwerfen",
  accountBackupDiscardHistoryWarning: "Die gespeicherte Sicherung und noch nicht importierte Nachrichten werden entfernt. Bereits wiederhergestellte Nachrichten bleiben erhalten.",
  accountBackupFriendsToggle: "Mit Freunden sichern",
  accountBackupFriendsOffTitle: "Nicht mehr bei Freunden sichern?",
  accountBackupFriendsOffDescription:
    "Das Ausschalten beendet die Backup-Freigabe auf diesem Gerät. Wenn du einen Widerruf unterschreibst, werden das Backup dieser Person und die Prüfnachweise auf diesem Gerät gelöscht. Die Zustellung und das Löschen entfernter Kopien lassen sich nicht bestätigen.",
  accountBackupWarnings: {
    importUnavailable: "Der ausstehende Backup-Import konnte nicht gelesen werden. Du kannst die Backup-Einstellungen weiterhin ändern.",
    more: "Weitere Freunde anzeigen",
    unsigned: "Einige Widerrufe benötigen noch deine Unterschrift.",
    unconfirmed: "Widerrufe signiert. Zustellung und Löschung entfernter Kopien sind unbestätigt.",
    partial: "Unvollständiges Backup gespeichert. Einige Einträge fehlen. Behalte dein vorheriges Backup.",
    partialUnconfirmed: "Einige Einträge fehlen und das Speichern konnte nicht bestätigt werden. Behalte dein vorheriges Backup.",
  },
  accountBackupFriendsOffConfirm: "Ausschalten",
  accountBackupBuddiesTitle: "Backup-Freunde",
  accountBackupBuddiesDescription: "Vertrauenswürdige Freunde bewahren gegenseitig ihre verschlüsselten Backups auf.",
  accountBackupHeldTotal: (friends: number, size: string) => {
    const plural = new Intl.PluralRules("de-DE").select(friends);
    return `Du bewahrst Backups für ${friends} ${plural === "one" ? "Freund" : "Freunde"} auf (${size}).`;
  },
  accountBackupWaitingUnlock: "Dein Kontoschlüssel ist gesperrt. Wähle „Jetzt sichern“ und gib bei Aufforderung dein App-Passwort ein.",
  accountBackupFinishPrompt: "Der Import eines Backups muss noch abgeschlossen werden.",
  accountBackupNoFriends: "Füge Freunde hinzu, um vertrauenswürdige Freunde auszuwählen.",
  accountBackupBuddyVerified: (ago: string) => `Du bist geschützt, bestätigt ${ago}`,
  accountBackupBuddyVerifiedNow: "Du bist geschützt, gerade eben bestätigt",
  accountBackupBuddyMutual: (name: string) => `${name} bewahrt dein Backup auf; noch nicht geprüft`,
  accountBackupBuddyWaiting: (name: string) => `Wartet darauf, dass ${name} dir ebenfalls vertraut`,
  accountBackupBuddyTrustsYou: (name: string) => `${name} hat dich gebeten, vertrauenswürdige Freunde zu werden`,
  accountBackupBuddyHolding: (size: string) => `Du bewahrst das Backup der Person auf (${size})`,
  accountBackupBuddyFailed: (code: string) =>
    commandErrorMessage("de", code, "settings.accountBackupBuddyFailed"),
  accountBackupBackUpNow: "Jetzt sichern",
  accountBackupBackingUp: "Wird gesichert…",
  accountBackupLast: (when: string) => `Letztes Backup ${when}`,
  accountBackupNone: "Noch kein Backup für deine Freunde.",
  accountBackupJustNow: "gerade eben",
  accountBackupUnverified: "Kein vertrauenswürdiger Freund hat dein Backup seit 14 Tagen geprüft.",
  accountBackupTitle: "Konto-Backup",
  accountBackupWarning: "Keine Garantie. Exportiere zur Sicherheit eine Kopie oder koppele ein anderes Gerät.",
  accountBackupPassword: "App-Passwort",
  accountBackupPasswordTitle: "App-Passwort",
  accountBackupPasswordReason: "Zum Schutz deines Konto-Backups.",
  accountBackupPasswordContinue: "Weiter",
  accountBackupRevealPassword: "Passwort anzeigen",
  accountBackupExport: "Backup exportieren",
  accountBackupSaving: "Wird exportiert…",
  accountBackupSaved: (destination: string) => `Konto-Backup gespeichert unter ${destination}`,
  accountBackupDurabilityUnconfirmed: (destination: string) =>
    `Backup gespeichert unter ${destination}, aber das Speichern konnte nicht bestätigt werden.`,
  accountBackupFailed: (code: string) =>
    commandErrorMessage("de", code, "settings.accountBackupFailed"),

  routeTitle: "Einstellungen",
  autoDownloadTitle: "Automatische Downloads",
  autoDownloadPhotos: "Fotos",
  autoDownloadEveryone: "Von allen",
  autoDownloadTrusted: "Freunde und meine Spaces",
  autoDownloadWifi: "Nur über WLAN",
  autoDownloadNever: "Nie",
  autoDownloadOtherFiles: "Videos und Dateien",
  autoDownloadOnTap: "Beim Antippen",
  mobileDataStorage: "Daten und Speicher",
  changeSection: "Einstellungsbereich wechseln",
  groupAccount: "Konto",
  groupExperience: "Erlebnis",
  groupNetwork: "Netzwerk",
  groupSystem: "System",
  sectionProfile: "Profil",
  sectionAccounts: "Konten",
  sectionAppearance: "Darstellung",
  sectionLanguage: "Sprache",
  sectionChat: "Chat",
  sectionPrivacy: "Privatsphäre",
  sectionActivity: "Aktivität",
  sectionContribution: "Dateifreigabe",
  sectionStorage: "Speicher",
  sectionNetwork: "Relays",
  sectionDevices: "Geräte",
  sectionDiagnostics: "Diagnose",
  sectionAbout: "Über",
  sectionHelp: "Hilfe",
  sectionWorkspaces: "Canvas",
  sectionVoice: "Sprachchat und Audio",
  sectionStickers: "Sticker",
  sectionBots: "Bots",
  chatTitle: "Chat",
  languageSectionTitle: "Sprache",
  languagePickerLabel: "App-Sprache",
  languageSystem: (resolved: string): string => `Systemstandard (${resolved})`,
  languageNames: {
    en: "Englisch",
    tr: "Türkisch",
    de: "Deutsch",
    es: "Spanisch",
    fr: "Französisch",
    "pt-BR": "Portugiesisch (Brasilien)",
  },
  languageNativeNames: {
    en: "English",
    tr: "Türkçe",
    de: "Deutsch",
    es: "Español",
    fr: "Français",
    "pt-BR": "Português (Brasil)",
  },
  profileTitle: "Profil",

  profileAccountId: "Deine Konto-ID",
  profileAccountIdCopy: "Konto-ID kopieren",
  profileAccountIdCopied: "Konto-ID kopiert",
  profileAccountIdCopyFailed: "Kopieren nicht möglich. Markiere die ID und kopiere sie.",
  profileBanner: "Banner",
  profileSaved: "Profil auf diesem Gerät gespeichert.",
  profileSavedOffline: "Wird geteilt, wenn du wieder online bist.",
  profileRefreshPending: "Dein Profil wurde möglicherweise gespeichert. Die neueste Version wird angezeigt.",
  profileRefreshFailed: "Dein Profil wurde möglicherweise gespeichert, aber es konnte nicht aktualisiert werden.",
  profileStale: "Das Profil hat sich geändert, während dieser Entwurf offen war. Setze den Entwurf vor dem Speichern zurück.",
  resetDraft: "Entwurf zurücksetzen",
  /** The save bar of a section whose draft differs from what is saved. */
  unsavedChanges: "Ungespeicherte Änderungen",
  discardChanges: "Verwerfen",
  statusNotPresence: "Wird Freunden angezeigt, nicht dein Online-Status.",
  appearanceTitle: "Darstellung",
  renderingTitle: "Rendering",
  material: "Material",
  materialGlass: "Glas",
  materialTinted: "Getönt",
  materialSolid: "Massiv",

  motion: "Bewegung",
  motionSystem: "System",
  motionFull: "Voll",
  motionReduced: "Reduziert",
  portals: "Portalübergänge",
  portalsFull: "Voll",
  portalsQuick: "Schnell",
  portalsOff: "Aus",
  playPreview: "Abspielen",
  portalPreviewLabel: "Portalvorschau",
  ambientEffects: "Umgebungseffekte",
  ambientOn: "An",
  ambientLow: "Niedrig",
  ambientOff: "Aus",

  density: "Dichte",
  densityComfortable: "Komfortabel",
  densityCompact: "Kompakt",
  appIconMatch: "App-Symbol an Look anpassen",
  appIconMatchDescription: "Das Symbol auf dem Startbildschirm folgt dem aktiven Look.",
  relayLabels: "Tab-Beschriftungen",

  homePlace: "Startort",

  keepChanges: "Änderungen behalten",
  cancelPreview: "Vorschau abbrechen",
  /** The bar that keeps a previewed look (THEME2). */
  previewBarLabel: "Vorschau",
  previewNote: "Du siehst Änderungen als Vorschau. Behalte sie, sonst werden sie beim Verlassen rückgängig gemacht.",
  resetAppearance: "Darstellung zurücksetzen",
  resetAppearanceConfirmTitle: "Darstellung zurücksetzen?",
  resetAppearanceConfirmBody:
    "Damit werden alle Darstellungseinstellungen auf diesem Gerät auf ihre Standardwerte zurückgesetzt.",
  resetAppearanceConfirmAction: "Zurücksetzen",
  appearanceSaveError: "Die Darstellung konnte auf diesem Gerät nicht gespeichert werden.",
  privacyTitle: "Identität und Privatsphäre",
  receiptsTitle: "Empfangsbestätigungen",
  receiptsDescription: "Wie deine Kontakte erfahren, was du empfangen und gelesen hast.",
  readReceipts: "Lesebestätigungen",
  readReceiptsDescription:
    "Zeige an, wenn du Nachrichten gelesen hast. Wenn aus, sendest und siehst du keine Lesebestätigungen.",
  receiptsLoadFailed: "Diese Einstellung konnte nicht geladen werden.",
  receiptsSaveFailed: "Die Änderung wurde nicht gespeichert. Versuch es erneut.",

  contributionTitle: "Dateifreigabe",
  contributionDescription: "Wie viel von den Dateien anderer dieses Gerät behält und teilt.",
  contributionSaved: "Freigabeeinstellungen gespeichert.",
  contributionRefreshPending: "Einstellungen wurden möglicherweise gespeichert. Die neuesten Werte werden angezeigt.",
  voiceTitle: "Sprachchat und Audio",

  voiceKeyboardTitle: "Tastatur",
  aboutTitle: "Über und Diagnose",
  quitTitle: "Beenden",
  quitHint: "Wenn du das Fenster schließt, läuft Yappers für Nachrichten und Anrufe weiter.",
  quitAction: "Yappers beenden",
  windowsStartupTitle: "Start",
  startWithWindows: "Mit Windows starten",
  windowsStartupFailed: "Der Windows-Start konnte nicht gelesen oder geändert werden. Versuche es erneut.",
  schemaVersion: "Datenformatversion",
  supportedSchemaVersion: "Neuestes unterstütztes Format",
  storeOpen: "Lokale Daten geöffnet",
  contentDegraded: "Der Dateispeicher hat Probleme",
  coarseNetwork: "Netzwerk",
  fontsTitle: "Schriften",
  fontLicensesTrigger: "Schriftlizenzen (OFL)",
  iconsTitle: "Symbole",
  /** `authors` is the artists' names joined into a list, `site` and `license` the library's. */
  iconsCredit: (authors: string, site: string, license: string) =>
    `Symbole von ${authors} aus ${site} (${license})`,
  iconLicenseTrigger: "Symbol-Lizenz (CC BY 3.0)",
  emojiCreditTitle: "Emoji",
  emojiGraphicsCredit:
    "Twemoji-Grafiken von Twitter und Mitwirkenden, gepflegt von jdecked/twemoji, unter Creative Commons Attribution 4.0 (CC BY 4.0). Quelle: github.com/jdecked/twemoji. Lizenz: creativecommons.org/licenses/by/4.0/.",
  emojiDataCredit:
    "Emoji-Daten von Emojibase (MIT), mit Unicode-CLDR-Annotationen unter der Unicode License v3. Grafiken und Daten sind lokal gebündelt.",
  emojiLicenseTrigger: "Emoji-Quellen und -Lizenzen",
  noiseCreditTitle: "Rauschunterdrückung",
  noiseCredit:
    "Die KI-Rauschunterdrückung verwendet RNNoise von Jean-Marc Valin, Mozilla und der Xiph.Org Foundation über die Bibliothek nnnoiseless von Joe Neeman (BSD-3-Clause).",
  noiseLicenseTrigger: "RNNoise-Lizenz",
  stickersCreditTitle: "Sticker",
  stickersCredit: (pack: string, author: string, license: string) => `${pack}: von ${author}, ${license}`,
  soundsCreditTitle: "Oberflächentöne",
  soundsCredit:
    "Die Oberflächentöne sind mit einer angepassten Kopie von Cuelume von Daniel Belyi synthetisiert, einer kuratierten Sammlung von Web-Audio-Interaktionstönen (MIT).",
  soundsLicenseTrigger: "Ton-Lizenz (MIT)",
  yes: "Ja",
  no: "Nein",
  sharingTitle: "Teilen",
  usageTitle: "Nutzung",
  storageTitle: "Speicher",
  storageFile: "Speicherdatei",
  storageLastCleanup: "Letzte Bereinigung",
  storageResultNever: "Noch nicht ausgeführt",
  storageResultStarted: "Letztes Mal unterbrochen",
  storageResultCompacted: (when: string): string => `Verdichtet ${when}`,
  storageResultTooLarge: "Zu groß für die automatische Bereinigung",
  storageResultNotWorth: "Keine Bereinigung nötig",
  storageFreeUp: "Platz freigeben",
  storageFreeUpDetail: "Gibt ungenutzten Platz frei, wenn Yappers startet.",
  storageCompactionQueued: "Die Bereinigung läuft beim nächsten Start von Yappers.",
  storageRequested: "Angefordert",
  storageRestartNow: "Jetzt neu starten",
  storageRestartFailed: "Yappers konnte nicht neu starten. Starte es selbst neu.",
  oldDataTitle: "Alte Daten",
  oldDataDescription:
    "Ordner, die Yappers beiseitegelegt hat, bleiben, bis du sie löschst. Beim Löschen werden zuerst ihre Schlüssel zerstört.",
  oldDataKept: (date: string): string => `Beiseitegelegt ${date}`,
  oldDataDatabase: "Datenbank",
  oldDataVault: "Schlüssel",
  oldDataContains: (parts: readonly string[]): string => `Enthält ${parts.join(" und ")}`,
  oldDataContainsNone: "Keine Datenbank und keine Schlüssel darin",
  oldDataFound: "Alte Daten gefunden",
  oldDataRecovered: "Wiederhergestellt",
  oldDataRecover: "Wiederherstellen",
  oldDataDelete: "Löschen",
  oldDataDeleteTitle: (name: string): string => `${name} löschen?`,
  oldDataDeleteDescription:
    "Damit wird der alte Datenordner dauerhaft gelöscht. Seine Schlüssel werden zuerst zerstört, und es kann nicht rückgängig gemacht werden.",
  oldDataDeletePrompt: (name: string): string => `Tippe ${name} ein, um ihn zu löschen.`,
  oldDataDeleteConfirm: "Alte Daten löschen",
  oldDataDeleteFailed: (code: string): string =>
    commandErrorMessage("de", code, "settings.oldDataDeleteFailed"),
  oldDataDeleted: "Alte Daten gelöscht.",
  oldDataReminder:
    "Deine alten Daten liegen weiterhin beiseite. Lösche sie, wenn du sie nicht mehr brauchst.",
  oldDataLoadFailed: "Die alten Datenordner konnten nicht gelesen werden.",
  reshare: "Erneut teilen",
  pause: "Pausieren",
  pauseDetail: "Pausiert das Bereitstellen von Kopien bis zum Fortsetzen; laufende Übertragungen werden ebenfalls angehalten.",
  resources: "Ressourcen",
  cacheCustom: "Eigene Größe",
  cacheUnit: "Größeneinheit",
  cacheSize: "Cache-Größe",
  /** `used` is the formatted size the copies take now. */
  cacheSizeDetail: (used: string): string =>
    `Space-Dateien anderer, die du geöffnet hast; am seltensten genutzte zuerst. Chat-Dateien werden getrennt aufbewahrt. ${used} belegt.`,
  cacheSizeNone: "Keins",
  cacheSizeUnlimited: "Unbegrenzt",
  contentLimit: "Inhaltslimit",
  contentLimitDetail: "Wie viele Kopien behalten werden. 0: keine behalten.",
  concurrentTransfers: "Gleichzeitige Übertragungen",
  concurrentTransfersDetail: "Gleichzeitig bereitgestellte Kopien. 0: nie Kopien bereitstellen.",
  uploadRate: "Uploadrate",
  uploadRateDetail: "Uploadgeschwindigkeit für Kopien. 0: Kopien nie hochladen.",
  /** The native custody preview supplies the estimated release count and bytes. */
  releaseCopiesTitle: "Einige Kopien freigeben?",
  contributionStale: "Diese Einstellungen haben sich geändert. Prüfe die aktualisierten Werte und speichere erneut.",
  releaseCopiesEstimate: (count: number, bytes: string) =>
    `Etwa ${count} Kopien (${bytes}) werden entfernt. Deine Uploads und empfangenen Chat-Dateien bleiben; ein erneuter Download braucht jemanden, der online ist.`,
  releaseCopiesConfirm: "Speichern und freigeben",
  releaseCopiesChanged: "Diese Einstellungen haben sich geändert, während du überlegt hast.",
  conditions: "Bedingungen",
  network: "Netzwerk",
  battery: "Akku",
  content: "Kopien",
  /** `used` and `limit` are formatted amounts of one kind (bytes or a count). */
  usageOfLimit: (used: string, limit: string): string => `${used} von ${limit}`,
  ownUsage: "Deine Dateien",
  /** `size` is a formatted byte size. */
  receivedUsage: "In Chats empfangen",
  ownUsageValue: (size: string, count: number): string => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? `${size} in 1 Datei` : `${size} in ${count} Dateien`;
  },
  networkRequireAllowed: "Nur in einem nicht getakteten Netzwerk",
  networkAllowUnknown: "Bei getaktetem Netzwerk pausieren",
  networkAllowConstrained: "Auch in einem getakteten Netzwerk",
  batteryRequireAllowed: "Nur am Stromnetz",
  batteryAllowUnknown: "Bei Akkubetrieb pausieren",
  batteryAllowConstrained: "Auch bei Akkubetrieb",
  networkSignal: (signal: ContentResourceSettings["networkSignal"]): string => {
    switch (signal) {
      case "allowed":
        return "Jetzt: nicht getaktet";
      case "constrained":
        return "Jetzt: getaktet";
      case "unknown":
        return "Jetzt: auf diesem Gerät nicht bekannt";
    }
  },
  batterySignal: (signal: ContentResourceSettings["batterySignal"]): string => {
    switch (signal) {
      case "allowed":
        return "Jetzt: am Stromnetz";
      case "constrained":
        return "Jetzt: bei Akkubetrieb";
      case "unknown":
        return "Jetzt: auf diesem Gerät nicht bekannt";
    }
  },
  decision: (decision: ContentResourceSettings["decision"]): string => {
    switch (decision) {
      case "allowed":
        return "An: Kopien werden Mitgliedern bereitgestellt, die fragen";
      case "disabled":
        return "Aus: nur deine eigenen Uploads werden bereitgestellt";
      case "paused":
        return "Pausiert: nur deine eigenen Uploads werden bereitgestellt";
      case "bandwidth_limit":
        return "Gestoppt: Die Uploadrate ist 0";
      case "network_constrained":
        return "Warten: Dieses Netzwerk ist getaktet";
      case "battery_constrained":
        return "Warten: Dieses Gerät läuft auf Akku";
      case "serve_concurrency_limit":
        return "Gestoppt: Gleichzeitige Übertragungen sind 0";
    }
  },
  storageScreenTitle: "Speicher",
  storageScreenDescription: "Was dieses Gerät behält und was später erneut geladen werden kann.",
  storageUsageTitle: "Belegung",
  storageUsageDescription: (total: string): string => `${total} auf diesem Gerät.`,
  storageCacheDisabled: "Automatische Zwischenspeicherung deaktiviert",
  storageNoLimit: "Kein automatisches Limit",
  storageOfLimit: (limit: string): string => `von ${limit} automatischem Limit`,
  storageByChat: "Belegung nach Chat",
  storagePartial: "Einige Chats konnten nicht gelesen werden; diese Zahlen sind eine Untergrenze.",
  storageKinds: {
    attachments: "Dateien",
    stickers: "Sticker",
    avatars_covers: "Avatare und Cover",
    yapp_state: "Yapp-Zustand",
    caches: "Caches",
  },
  storageAllChats: "Alle Chats",
  storageAllKinds: "Alle Arten",
  storageFilterKind: "Dateiart",
  storageFilterChat: "Chat",
  storageSort: "Sortieren",
  storageSortDate: "Neueste",
  storageSortSize: "Größte",
  storageSortName: "Name",
  storageSelectAll: "Alle gelisteten Dateien auswählen",
  storageSelectFile: (name: string): string => `${name} auswählen`,
  storageDelete: "Lokale Kopien löschen",
  storageDeleteSelected: (count: number): string => `${count} löschen`,
  storageDeleteTitle: "Lokale Kopien löschen?",
  storageDeleteConfirm: (count: number, size: string): string =>
    `${count} Dateien (${size}) verlassen dieses Gerät. Die Chats behalten ihre Nachrichten, und die Dateien können erneut geladen werden.`,
  storageDeleteLastCopy: (count: number, size: string): string =>
    `${count} Dateien (${size}) enthalten einen eigenen Upload oder eine Direktnachricht-Datei, die die andere Person noch brauchen kann. Diese letzten Kopien lassen sich von diesem Gerät aus nicht wiederherstellen.`,
  storageDeleted: (count: number): string => `${count} lokale Dateien gelöscht.`,
  storageDeleteResult: (removed: number, failed: number): string =>
    `${removed} gelöscht; ${failed} blieben.`,
  storageChanged: "Die Speicherliste hat sich geändert. Prüfen und erneut versuchen.",
  storageEmpty: "Keine Dateien passen zu diesen Filtern.",
  storageOwnUpload: "Dein Upload",
  storageLastCopy: "Letzte Kopie",
  storageUnshared: "Nicht geteilt",
  storageStopSharing: "Nicht mehr teilen",
  storageResumeSharing: "Wieder teilen",
  storageFilesTitle: "Dateien",
  storageFilesDescription: (count: number): string =>
    `${count} geladene Dateien, die dieses Gerät löschen oder nicht mehr teilen kann.`,
  storageYappsTitle: "Yapps",
  storageYappsDescription:
    "Yapp-Daten, die dieses Gerät aufbewahrt. Löschen hier löscht nie die Nachricht, und andere Mitglieder behalten ihre Kopien.",
  storageYappsEmpty: "Kein Yapp hat Daten auf diesem Gerät.",
  storageYappWhere: {
    dm: (chat: string): string => `Direktnachricht mit ${chat}`,
    channel: (chat: string): string => chat,
    room: (chat: string): string => `App-Raum ${chat}`,
  },
  storageYappOpened: (date: string): string => `Zuletzt geöffnet ${date}`,
  storageYappNeverOpened: "Auf diesem Gerät nicht geöffnet",
  storageYappSize: (size: string): string => `Etwa ${size}`,
  storageYappParts: (state: string, storage: string, app: string): string =>
    `gemeinsamer Zustand ${state}, lokaler Speicher ${storage}, App ${app}`,
  storageYappHosted: "Du hostest es",
  storageYappKept: {
    dm: "Der gemeinsame Zustand gehört zum Nachrichtenverlauf. Um das Yapp samt Daten von diesem Gerät zu entfernen, öffne die App-Info und wähle „Aus diesem Chat entfernen“.",
    channel: "Du hostest dieses Yapp. Lösche die Yapp-Nachricht im Kanal, um das Hosting zu beenden und den gemeinsamen Zustand zu entfernen.",
    room: "Der Raum braucht diesen gemeinsamen Zustand. Für einen Neustart für alle bitte die Raumverwaltung, die App zu ersetzen.",
  },
  storageYappDelete: "Daten löschen",
  storageYappDeleteLabel: (name: string): string => `Daten von ${name} löschen`,
  storageYappDeleteTitle: (name: string): string => `Daten von ${name} löschen?`,
  storageYappDeleteConfirm: (size: string): string =>
    `Etwa ${size} verlassen dieses Gerät: der lokale Speicher des Yapps und seine Kopie des gemeinsamen Zustands. Die Nachricht bleibt im Chat, und andere Mitglieder behalten ihre Kopien. Öffnest du das Yapp wieder, kommt der gemeinsame Zustand von ihnen zurück.`,
  storageYappDeleteKeptConfirm: (size: string, hosted: boolean): string =>
    `Etwa ${size} lokaler Speicher dieses Yapps verlassen dieses Gerät. ${hosted ? "Du hostest dieses Yapp, daher bleibt" : "In diesem Chat bleibt"} sein gemeinsamer Zustand hier. Die Nachricht bleibt, und andere Mitglieder behalten ihre Kopien.`,
  storageYappDeleteAll: "Alle Yapp-Daten löschen",
  storageYappDeleteAllTitle: "Alle Yapp-Daten auf diesem Gerät löschen?",
  storageYappDeleteAllConfirm: (count: number, size: string): string =>
    `${count === 1 ? "1 Yapp" : `${count} Yapps`}, etwa ${size}. Nachrichten und geschützte gemeinsame Daten bleiben erhalten. Lokal gespeicherte Daten auf diesem Gerät werden endgültig gelöscht.`,
  storageYappDeleted: (size: string): string => `Yapp-Daten gelöscht, ${size} frei.`,
  storageYappDeleteResult: (cleared: number, failed: number): string =>
    `${cleared} gelöscht; ${failed} geblieben.`,
  storageYappAutoTitle: "Automatische Bereinigung",
  storageYappAuto:
    "Die lokalen Daten eines Yapps werden gelöscht, wenn seine Nachricht gelöscht wird. Nach 30 Tagen ohne Öffnen wird nur der gemeinsame Zustand entfernt, den dieses Gerät aus dem Chat zurückholen kann; der eigene Speicher des Yapps bleibt, bis du ihn löschst. Yapps, die du hostest, bleiben.",
  storageYappAutoPending: "Die erste Prüfung läuft kurz nach dem Start der App.",
  storageYappAutoNone: (date: string): string => `Nichts zu bereinigen. Letzte Prüfung ${date}.`,
  storageYappAutoFreed: (size: string, count: number, date: string): string =>
    `Seit dem Start der App ${size} aus ${count} Yapps freigegeben. Letzte Prüfung ${date}.`,
  storageLimitTitle: "Automatisches Cache-Limit",
  storageLimitDescription:
    "Beim Erreichen des Limits werden zuerst die ältesten Dateien anderer entfernt. Deine Uploads und DM-Dateien bleiben; eine geöffnete Datei wird erneut geladen.",
  storageLimit: "Cache-Limit",
  storageLimitSaved: "Speicherlimit gespeichert.",
  storagePruneTitle: "Platz freigeben",
  storagePruneDescription: "Ältere lokale Kopien entfernen, die ältesten zuerst. Letzte Kopien bleiben.",
  storagePrune: "Ältere Kopien entfernen",
  storagePruneAges: {
    2592000000: {
      label: "Älter als 30 Tage",
      confirm: "Lokale Kopien älter als 30 Tage im gewählten Chat und in der gewählten Art entfernen? Nachrichten und Dateien in den Chats bleiben.",
    },
    7776000000: {
      label: "Älter als 90 Tage",
      confirm: "Lokale Kopien älter als 90 Tage im gewählten Chat und in der gewählten Art entfernen? Nachrichten und Dateien in den Chats bleiben.",
    },
    31536000000: {
      label: "Älter als ein Jahr",
      confirm: "Lokale Kopien älter als ein Jahr im gewählten Chat und in der gewählten Art entfernen? Nachrichten und Dateien in den Chats bleiben.",
    },
  },
  storagePruned: (removed: number, size: string, failed: number): string =>
    `${removed} Dateien (${size}) entfernt${failed > 0 ? `; ${failed} blieben` : ""}.`,
  storagePruneTarget: "Verkleinern auf",
  storagePruneToSize: "Verkleinern",
  storagePruneTargetDescription: (size: string): string =>
    `Kopien, die du im gewählten Chat und in der gewählten Art entfernen kannst: ${size}. Beim Verkleinern gehen die ältesten zuerst, bis es passt.`,
  storagePruneTargetConfirm: (size: string): string =>
    `Die ältesten lokalen Kopien im gewählten Chat und in der gewählten Art entfernen, bis höchstens ${size} bleiben? Letzte Kopien, Nachrichten und Dateien in den Chats bleiben.`,
  error: (code: string): string => commandErrorMessage("de", code, "settings.error"),
} as const;
