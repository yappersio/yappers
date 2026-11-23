/**
 * The shared-content panel (test round 1, T23): the media, files and links of a direct
 * conversation or a Space channel, in a panel from the right of it. `scope` says which of the two
 * the panel sits in.
 */
type Kind = "media" | "files" | "links";
type Scope = "dm" | "channel" | "group";

export const sharedContentMessages = {
  // Opening and closing.
  open: "Geteilte Medien, Dateien und Links",
  title: "Geteilte Inhalte",
  // Back leaves the panel for the column's own: a DM's profile, a channel's members.
  backToProfile: "Zurück zum Profil",
  backToChat: "Zurück zum Chat",
  titleGroup: (name: string) => `Geteilt in ${name}`,
  backToMembers: "Zurück zu den Mitgliedern",
  titleDm: (name: string) => `Geteilt mit ${name}`,
  titleChannel: (name: string) => `Geteilt in #${name}`,

  // Tabs and search.
  tabsLabel: "Art der geteilten Inhalte",
  media: "Medien",
  files: "Dateien",
  links: "Links",
  searchLabel: (kind: Kind) => (kind === "links" ? "Links suchen" : "Dateinamen suchen"),
  searchPlaceholder: (kind: Kind) => (kind === "links" ? "Links suchen" : "Namen suchen"),
  clearSearch: "Suche leeren",

  // The lists.
  listLabel: (kind: Kind) =>
    kind === "media" ? "Geteilte Fotos und Videos" : kind === "files" ? "Geteilte Dateien" : "Geteilte Links",
  loading: "Geteilte Inhalte werden geladen…",
  errorTitle: "Geteilte Inhalte konnten nicht geladen werden",
  retry: "Erneut versuchen",
  emptyTitle: (kind: Kind) =>
    kind === "media" ? "Noch keine Fotos oder Videos" : kind === "files" ? "Noch keine Dateien" : "Noch keine Links",
  emptyDetail: (kind: Kind, scope: Scope) => {
    const where = scope === "dm" ? "dieser Unterhaltung" : scope === "group" ? "dieser Gruppe" : "diesem Kanal";
    return kind === "media"
      ? `Fotos und Videos, die in ${where} geteilt wurden, erscheinen hier.`
      : kind === "files"
        ? `Dateien, die in ${where} geteilt wurden, erscheinen hier.`
        : `Links, die in ${where} geteilt wurden, erscheinen hier.`;
  },
  noMatch: (query: string) => `Nichts passt zu „${query}“ in den geladenen Inhalten.`,
  newerItems: "Neuere Einträge",
  keepLooking: "Weitersuchen",
  lookingOlder: "Ältere Nachrichten werden durchsucht…",
  moreFailed: "Der nächste Teil konnte nicht geladen werden.",
  end: (scope: Scope) =>
    scope === "dm" ? "Das ist alles in dieser Unterhaltung." : scope === "group" ? "Das ist alles in dieser Gruppe." : "Das ist alles in diesem Kanal.",

  // A row.
  showInChatFor: (name: string) => `Zeige ${name} im Chat`,
  openFile: (name: string) => `${name} öffnen`,
  downloadFile: (name: string) => `${name} herunterladen`,
  saveFile: (name: string) => `${name} speichern`,
  openLink: (url: string) => `Link ${url} öffnen`,
  fromYou: "Du",
  onDevice: "Auf diesem Gerät",
  notOnDevice: "Nicht heruntergeladen",
  waiting: "Warten…",

  // Showing a message in the chat.
  jumpMissing: "Diese Nachricht ist nicht mehr hier.",
  jumpFailed: "Diese Nachricht konnte nicht geöffnet werden. Versuche es erneut.",
  jumpFurther: "Diese Nachricht liegt weiter zurück.",
  keepLoading: "Weiter laden",
  // The conversation, after "Show in chat" opened an older stretch of it.
  viewingOlder: "Du siehst ältere Nachrichten.",
  backToNewest: "Zurück zu den neuesten",
} as const;
