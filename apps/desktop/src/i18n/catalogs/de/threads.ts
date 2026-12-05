/** Threads and forum channels (docs/design/threads.md). */
type AgoUnit = "m" | "h" | "d";

export const threadsMessages = {
  createThread: "Thread erstellen",
  openThread: "Thread öffnen",
  threadReplies: (count: number): string => (count === 1 ? "1 Antwort" : `${count} Antworten`),
  threadNoReplies: "Noch keine Antworten",
  threadLastReply: (count: number, ago: string): string =>
    `${count === 1 ? "1 Antwort" : `${count} Antworten`} · letzte Antwort ${ago}`,
  threadSummaryLabel: (title: string): string => `Thread öffnen: ${title}`,
  threadStarted: "hat einen Thread gestartet",
  threadSeparator: " · ",
  threadSeeAll: "Alle Threads ansehen",
  threadAgoNow: "gerade eben",
  threadAgo: (count: number, unit: AgoUnit): string =>
    `${count} ${unit === "m" ? "Min." : unit === "h" ? "Std." : "T."}`,
  threadMediaPreview: "Hat einen Anhang gesendet",

  threadsTitle: "Threads",
  threadsOpen: "Threads",
  threadsTabsLabel: "Thread-Status",
  threadsTabActive: "Aktiv",
  threadsTabArchived: "Archiviert",
  threadsEmptyActive: "Keine aktiven Threads. Starte einen, um etwas in Ruhe zu besprechen.",
  threadsEmptyArchived: "Noch nichts archiviert.",
  threadsLoading: "Threads werden geladen…",
  threadsErrorTitle: "Threads wurden nicht geladen",
  threadsRetry: "Erneut versuchen",
  threadsListLabel: (channelName: string): string => `Threads in ${channelName}`,
  newThread: "Neuer Thread",
  threadUnread: (count: number): string =>
    count === 1 ? "1 ungelesene Nachricht" : `${count} ungelesene Nachrichten`,
  threadBadgeLocked: "Gesperrt",
  threadBadgeHidden: "Ausgeblendet",
  threadBadgeFollowing: "Gefolgt",
  threadUnhideAction: "Einblenden",

  sidebarThreadLabel: (title: string): string => `Thread: ${title}`,
  sidebarMoreThreads: (count: number): string =>
    count === 1 ? "1 weiterer Thread" : `${count} weitere Threads`,

  threadPanelTitle: "Thread",
  threadClose: "Thread schließen",
  threadOpenFull: "In voller Größe öffnen",
  threadBackToChannel: "Zurück zum Kanal",
  threadActions: "Thread-Aktionen",
  threadJoin: "Beitreten",
  threadLeave: "Verlassen",
  threadRename: "Thread umbenennen",
  threadArchive: "Thread archivieren",
  threadUnarchive: "Wiederherstellen",
  threadLock: "Thread sperren",
  threadUnlock: "Thread entsperren",
  threadHide: "Thread ausblenden",
  threadUnhide: "Thread einblenden",
  threadHideForMe: "Für mich ausblenden",
  threadAutoArchive: "Automatisch archivieren",
  threadAutoArchiveOption: (value: "1h" | "24h" | "3d" | "1w"): string => {
    switch (value) {
      case "1h":
        return "Nach 1 Stunde";
      case "24h":
        return "Nach 24 Stunden";
      case "3d":
        return "Nach 3 Tagen";
      case "1w":
        return "Nach 1 Woche";
    }
  },
  threadsHeaderUnread: "Ungelesene Nachrichten in gefolgten Threads",
  threadStartedFrom: "Gestartet bei dieser Nachricht",
  threadPostLabel: "Ursprünglicher Beitrag",
  threadEmpty: "Noch keine Antworten. Sag etwas.",
  threadLoading: "Thread wird geladen…",
  threadErrorTitle: "Der Thread wurde nicht geladen",
  threadGone: "Dieser Thread ist nicht mehr verfügbar.",
  threadArchivedNotice: "Dieser Thread ist archiviert.",
  threadLockedNotice: "Dieser Thread ist gesperrt.",
  threadNoReplyAccess: "Du kannst in diesem Thread nicht antworten.",
  threadComposerPlaceholder: (title: string): string => `In ${title} antworten`,
  threadTimelineLabel: (title: string): string => `Nachrichten in ${title}`,

  threadCreateTitle: "Thread erstellen",
  threadRenameTitle: "Thread umbenennen",
  threadNameLabel: "Thread-Name",
  threadCreateSubmit: "Erstellen",
  threadRenameSubmit: "Speichern",
  threadNameRequired: "Gib dem Thread einen Namen.",
  threadFirstMessageLabel: "Erste Nachricht",

  threadHideConfirmTitle: "Diesen Thread für alle ausblenden?",
  threadHideConfirmDetail: "Mitglieder sehen ihn nicht mehr. Moderatoren können ihn wieder einblenden.",
  threadHideConfirm: "Thread ausblenden",
  threadHiddenForMe: "Thread für dich ausgeblendet",
  threadUndo: "Rückgängig",
  threadActionFailed: "Das hat nicht geklappt",

  forumPostsLabel: (channelName: string): string => `Beiträge in ${channelName}`,
  forumNewPost: "Neuer Beitrag",
  forumSortLabel: "Beiträge sortieren",
  forumSortActivity: "Letzte Aktivität",
  forumSortCreated: "Neueste zuerst",
  forumTagFilterLabel: "Nach Tag filtern",
  forumAllTags: "Alle",
  forumEmpty: "Noch keine Beiträge. Starte den ersten.",
  forumNoMatch: "Keine Beiträge mit diesem Tag.",
  forumLoading: "Beiträge werden geladen…",
  forumErrorTitle: "Beiträge wurden nicht geladen",
  forumPostBy: (author: string): string => `von ${author}`,
  forumPostLabel: (title: string): string => `Beitrag öffnen: ${title}`,
  forumLastActivity: (ago: string): string => `zuletzt aktiv: ${ago}`,
  forumUnknownTag: "Tag",

  forumPostDialogTitle: "Neuer Beitrag",
  forumPostTitleLabel: "Titel",
  forumPostBodyLabel: "Beitrag",
  forumPostTagsLabel: "Tags",
  forumPostTagsHint: (max: number): string => `Wähle bis zu ${max}.`,
  forumPostTagRequired: "Wähle mindestens einen Tag.",
  forumPostTitleRequired: "Gib dem Beitrag einen Titel.",
  forumPostBodyRequired: "Schreib zuerst etwas.",
  forumPostSubmit: "Veröffentlichen",

  forumTagsTab: "Tags",
  forumTagsHeading: "Beitrags-Tags",
  forumTagsHint: "Tags helfen beim Finden von Beiträgen. Bis zu 20.",
  forumTagsLoading: "Tags werden geladen…",
  forumTagsErrorTitle: "Tags wurden nicht geladen",
  forumTagNameLabel: "Tag-Name",
  forumTagEmojiLabel: "Emoji",
  forumTagAdd: "Tag hinzufügen",
  forumTagRemove: (name: string): string => `Tag ${name} entfernen`,
  forumTagsRequire: "Jeder Beitrag braucht einen Tag",
  forumTagsSave: "Tags speichern",
  forumTagsSaved: "Tags gespeichert",
  forumTagsEmpty: "Noch keine Tags.",
} as const;
