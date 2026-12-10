export const inboxMessages = {
  buddyNotificationBody: "Auch hinzufügen?",
  unread: "Ungelesen",
  approved: "Genehmigt",
  confirmRequest: (actor: string, space: string) => (space ? `${actor} / ${space}` : actor),
  title: "Benachrichtigungen",
  empty: "Keine neuen Benachrichtigungen",
  markAll: "Alle als gelesen markieren",
  markUnread: "Als ungelesen markieren",
  remove: "Benachrichtigung entfernen",
  read: "Als gelesen markieren",
  today: "Heute",
  earlier: "Früher",
  older: "Älter",
  allNotifications: "Alle Benachrichtigungen",
  accept: "Annehmen",
  decline: "Ablehnen",
  approve: "Genehmigen",
  call: "Zurückrufen",
  videoCall: "Videoanruf",
  recheck: "Erneut prüfen",
  open: "Öffnen",
  now: "Jetzt",
  always: "Immer an",
  categories: "Benachrichtigungskategorien",
  reactions: "Reaktionen auf meine Nachrichten",
  voice: "Sprachaktivität von Freunden",
  inviteBackground: "Aktiviere Nachrichten, um Einladungen zu erhalten, während die App geschlossen ist.",
  failed: "Konnte nicht abgeschlossen werden. Versuche es erneut.",
  storage: "Benachrichtigungen konnten auf diesem Gerät nicht gespeichert werden",
  delivery: "Zustellprotokoll",
  diagnostics: "Diagnose",
  category: (
    key: "friends" | "spaces" | "messages" | "calls" | "security" | "backup" | "files" | "app",
  ) =>
    (
      ({
        friends: "Freunde",
        spaces: "Spaces",
        messages: "Nachrichten",
        calls: "Anrufe",
        security: "Sicherheit",
        backup: "Backups",
        files: "Dateien",
        app: "App",
      }) as Record<string, string>
    )[key],
  outcome: (
    key:
      | "accepted"
      | "declined"
      | "handled"
      | "read"
      | "returned"
      | "joined"
      | "added"
      | "verified"
      | "gone"
      | "dismissed",
  ) =>
    (
      ({
        accepted: "Angenommen",
        declined: "Abgelehnt",
        handled: "Anderswo erledigt",
        read: "Gelesen",
        returned: "Zurückgerufen",
        joined: "Space geöffnet",
        added: "Hinzugefügt",
        verified: "Bestätigt",
        gone: "Nicht mehr wartend",
        dismissed: "Nicht jetzt",
      }) as Record<string, string>
    )[key],
};
export const inboxTitles = {
  reportReceived: "Meldung eingegangen",
  friendRequest: (a: string) => `${a} möchte mit dir befreundet sein`,
  friendAccepted: (a: string) => `${a} ist jetzt dein Freund`,
  messageRequest: (a: string) => `${a} hat eine Nachrichtenanfrage gesendet`,
  joinRequest: (a: string) => `${a} möchte beitreten`,
  joinApproved: "Deine Beitrittsanfrage wurde genehmigt",
  joinDeclined: "Deine Beitrittsanfrage wurde abgelehnt",
  spaceInvite: (a: string) => `${a} hat dich eingeladen`,
  roleChanged: "Deine Space-Rolle hat sich geändert",
  ownershipOffered: (a: string) => (a ? `${a} hat dir das Eigentum angeboten` : "Dir wurde das Eigentum angeboten"),
  spaceRemoved: "Dein Zugriff auf den Space ist beendet",
  mention: (a: string, n: number) => (n > 1 ? `${n} neue Erwähnungen` : `${a} hat dich erwähnt`),
  reply: (a: string, n: number) => (n > 1 ? `${n} neue Antworten` : `${a} hat dir geantwortet`),
  roleMention: (a: string, n: number) =>
    n > 1 ? `${n} neue Gruppenerwähnungen` : `${a} hat deine Gruppe erwähnt`,
  directMessage: (a: string, n: number) =>
    n > 1 ? `${a}: ${n} neue Nachrichten` : `${a} hat eine Nachricht gesendet`,
  channelMessage: (a: string) => `${a} hat im Kanal geschrieben`,
  reaction: (a: string) => (a ? `${a} hat auf deine Nachricht reagiert` : "Eine neue Reaktion auf deine Nachricht"),
  missedCall: (a: string) => `${a}: verpasster Anruf`,
  missedVideoCall: (a: string) => `${a}: verpasster Videoanruf`,
  voiceActivity: (a: string) => `${a} ist im Sprachkanal`,
  screenShare: (a: string) => `${a} teilt den Bildschirm`,
  historyRequest: (a: string) => `${a} bittet um deinen Chatverlauf`,
  historyRequestedElsewhere: (a: string) => `Der Chatverlauf mit ${a} wurde anderswo angefordert`,
  deviceAdded: "Ein neues Gerät wurde deinem Konto hinzugefügt",
  deviceRemoved: "Ein Gerät wurde aus deinem Konto entfernt",
  accountRestored: "Dein Konto wurde auf einem neuen Gerät wiederhergestellt",
  buddyPicked: (a: string) => `${a} hat dich zum vertrauenswürdigen Freund gemacht`,
  backupStale: "Prüfe dein Backup erneut",
  backupFound: "Dein Konto-Backup wurde gefunden",
  downloadComplete: "Download abgeschlossen",
  downloadFailed: "Download fehlgeschlagen",
  updateAvailable: "Ein Update ist bereit",
  deliveryDegraded: "Die Zustellung an offline Freunde kann sich verzögern",
  oldDataReminder: "Deine alten Daten sind noch auf diesem Gerät",
};
export const backupBuddyMessages = {
  title: "Vertrauenswürdiger Freund",
  action: (name: string) => `${name} als vertrauenswürdigen Freund hinzufügen`,
  actionShort: "Als vertrauten Freund hinzufügen",
  manage: "Einstellungen für vertrauenswürdige Freunde",
  stop: "Entfernen",
  benefit:
    "Ihr bewahrt gegenseitig euer verschlüsseltes Backup auf; jeder von euch kann vom anderen wiederherstellen.",
  enable: "Backups für Freunde werden ebenfalls aktiviert.",
  stopTitle: "Vertrauenswürdigen Freund entfernen",
  stopDescription: "Dieser Freund ist danach kein vertrauenswürdiger Freund mehr.",
  done: "Vertrauenswürdiger Freund hinzugefügt",
  stopped: "Vertrauenswürdiger Freund entfernt",
  alreadyKnown: "Diese Änderung war bereits so.",
  stale: "Es gilt bereits eine neuere Vertrauensaussage. Aktualisiere und versuche es erneut.",
  states: {
    none: (name: string) => `${name} ist noch kein vertrauenswürdiger Freund`,
    requested: (name: string) => `${name} hat dich gebeten, vertrauenswürdige Freunde zu werden`,
    trusted: (name: string) => `Wartet darauf, dass ${name} dir ebenfalls vertraut`,
    mutual: (name: string) => `${name} bewahrt dein Backup auf; noch nicht geprüft`,
    verified: (name: string) => `${name} bewahrt dein Backup auf, geprüft`,
  },
  addBack: "Gegenseitig hinzufügen",
  tagWaiting: "Wartet auf die Person",
  tag: "Vertraut",
  protectedBy: (names: string) => `Geschützt von ${names}`,
  youProtect: (names: string) => `Du schützt ${names}`,
  nudge: "Mit einem Freund sichern",
  nudgeAction: "Einrichten",
  notFriend: "Befreundet euch zuerst",
  failed: "Dein vertrauenswürdiger Freund konnte nicht aktualisiert werden. Versuche es erneut.",
};
