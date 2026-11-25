// The recovery flow and Settings > Storage's old data (design: data-recovery-mode.md). The
// backend's category labels are English data, never shown; these keys word them. A category's
// note code picks its line here; no host text is shown.
export const salvageMessages = {
  offerTitle: "Alte Daten wiederherstellen",
  offerStep: "Deine alten Daten wurden beiseitegelegt. Nichts wurde gelöscht.",
  offerDetail:
    "Die Wiederherstellung liest den alten Ordner, ohne ihn zu ändern. Der Ordner bleibt, bis du ihn unter Einstellungen > Speicher löschst.",
  recover: "Daten wiederherstellen",
  notNow: "Nicht jetzt",
  scanTitle: "Alte Daten werden gelesen",
  scanning: "Deine alten Daten werden gelesen…",
  scanningDetail: "Der alte Ordner wird nur gelesen. Das kann einen Moment dauern.",
  foundTitle: "Was gefunden wurde",
  foundResult: "Wähle aus, was zurückkommen soll.",
  importingTitle: "Deine Daten kommen zurück",
  importingStep: (done: string) => {
    const plural = new Intl.PluralRules("de-DE").select(Number(done));
    return `${done} ${plural === "one" ? "Kategorie" : "Kategorien"} fertig.`;
  },
  importingHint: "Du kannst Yappers weiter nutzen, während das läuft.",
  importSelected: "Ausgewählte wiederherstellen",
  requiredLabel: "Erforderlich",
  stateAvailable: "Verfügbar",
  stateRecovered: "Wiederhergestellt",
  stateNotImported: "Nicht wiederhergestellt",
  stateFailed: "Konnte nicht wiederhergestellt werden",
  stateAnotherVersion: "Von einer anderen Version geschrieben, nicht lesbar",
  stateUnreadable: "Konnte nicht gelesen werden",
  stateNotFound: "In den alten Daten nicht gefunden",
  noteAccountAlreadyRestored: "Bereits auf diesem Gerät",
  noteDatabaseUnreadable: "Die alte Datenbank konnte nicht gelesen werden",
  noteFileIndexUnreadable: "Die alte Dateiliste konnte nicht gelesen werden",
  noteFileStoreMissing: "Die alten Dateien fehlen",
  noteReissuedAfterDeviceChange: "Automatisch neu ausgestellt",
  stateNeedsAccountKey: "Braucht den Kontoschlüssel",
  stateNeedsOldDeviceKey: "Braucht den alten Geräteschlüssel",
  stateAfterAccountRestored: "Nachdem das Konto wiederhergestellt ist",
  stateRead: (count: string) => `${count} gelesen`,
  stateDamaged: (count: string) => {
    const plural = new Intl.PluralRules("de-DE").select(Number(count));
    return `${count} beschädigte ${plural === "one" ? "Zeile wird" : "Zeilen werden"} übersprungen`;
  },
  stateSkipped: (count: string) => `${count} übersprungen`,
  categoryKeys: "Konto- und Geräteschlüssel",
  categoryProfile: "Profil",
  categoryFriends: "Freunde",
  categoryBlocks: "Blockierte und ignorierte Personen",
  categorySpaces: "Spaces",
  categoryDmHistory: "DM-Verlauf",
  categoryBackupBuddies: "Backup-Freunde",
  categoryHeldCopies: "Backups, die du für Freunde aufbewahrst",
  categorySettings: "Einstellungen",
  categorySentFiles: "Dateien, die du gesendet hast",
  passwordLabel: "Altes App-Passwort",
  passwordDescription: "Das Passwort, das die alten Daten auf diesem Gerät geschützt hat.",
  rootMissingTitle: "Der Kontoschlüssel ist nicht auf diesem Gerät",
  rootMissingDetail:
    "Dieses Gerät hat einen eigenen Schlüssel, aber der Kontoschlüssel wurde hier nie gespeichert. Stelle das Konto mit deinen Wiederherstellungswörtern wieder her oder koppele ein anderes Gerät.",
  rootMissingLocal: "Bis dahin können nur Einstellungen wiederhergestellt werden.",
  rootMissingAccount: "Nachrichten, Dateien und Einstellungen können weiterhin wiederhergestellt werden.",
  skip: "Überspringen",
  skipTitle: "Wiederherstellung beenden?",
  skipDetail:
    "Deine alten Daten bleiben in ihrem Ordner. Du kannst sie später unter Einstellungen > Speicher wiederherstellen.",
  skipConfirm: "Wiederherstellung beenden",
  keepRecovering: "Weiter wiederherstellen",
  doneTitle: "Wiederherstellung abgeschlossen",
  doneLead: "Deine alten Daten bleiben in einem separaten Ordner, bis du sie löschst.",
  openSettings: "Einstellungen > Speicher öffnen",
  summary: (read: string, damaged: string, skipped: string): string => {
    const plural = new Intl.PluralRules("de-DE");
    const parts = [`${read} ${plural.select(Number(read)) === "one" ? "Eintrag" : "Einträge"} wiederhergestellt.`];
    if (damaged !== "0") {
      parts.push(`${damaged} beschädigte ${plural.select(Number(damaged)) === "one" ? "Zeile" : "Zeilen"} übersprungen.`);
    }
    if (skipped !== "0") {
      parts.push(`${skipped} ${plural.select(Number(skipped)) === "one" ? "Eintrag" : "Einträge"} übersprungen.`);
    }
    return parts.join(" ");
  },
  failedTitle: "Wiederherstellung beendet",
  retryRemaining: "Erneut versuchen",
  stoppedTitle: "Wiederherstellung beendet",
  stoppedLead:
    "Deine alten Daten liegen weiterhin beiseite. Du kannst sie später unter Einstellungen > Speicher wiederherstellen.",
  unavailableTitle: "Keine alten Daten gefunden",
  unavailableLead: "Auf diesem Gerät gibt es keinen alten Datenordner zum Wiederherstellen.",
  failureGeneric: "Die Wiederherstellung konnte nicht abgeschlossen werden. Versuche es erneut.",
} as const;
