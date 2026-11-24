/**
 * The shared-content panel (test round 1, T23): the media, files and links of a direct
 * conversation or a Space channel, in a panel from the right of it. `scope` says which of the two
 * the panel sits in.
 */
type Kind = "media" | "files" | "links";
type Scope = "dm" | "channel" | "group";

export const sharedContentMessages = {
  // Opening and closing.
  open: "Médias, fichiers et liens partagés",
  title: "Contenu partagé",
  // Back leaves the panel for the column's own: a DM's profile, a channel's members.
  backToProfile: "Retour au profil",
  backToChat: "Retour à la conversation",
  titleGroup: (name: string) => `Partagé dans ${name}`,
  backToMembers: "Retour aux membres",
  titleDm: (name: string) => `Partagé avec ${name}`,
  titleChannel: (name: string) => `Partagé dans #${name}`,

  // Tabs and search.
  tabsLabel: "Type de contenu partagé",
  media: "Médias",
  files: "Fichiers",
  links: "Liens",
  searchLabel: (kind: Kind) => (kind === "links" ? "Rechercher des liens" : "Rechercher des noms de fichiers"),
  searchPlaceholder: (kind: Kind) => (kind === "links" ? "Rechercher des liens" : "Rechercher des noms"),
  clearSearch: "Effacer la recherche",

  // The lists.
  listLabel: (kind: Kind) =>
    kind === "media" ? "Photos et vidéos partagées" : kind === "files" ? "Fichiers partagés" : "Liens partagés",
  loading: "Chargement du contenu partagé…",
  errorTitle: "Le contenu partagé ne s'est pas chargé",
  retry: "Réessaie",
  emptyTitle: (kind: Kind) =>
    kind === "media" ? "Aucune photo ni vidéo pour l'instant" : kind === "files" ? "Aucun fichier pour l'instant" : "Aucun lien pour l'instant",
  emptyDetail: (kind: Kind, scope: Scope) => {
    const where = scope === "dm" ? "cette conversation" : scope === "group" ? "ce groupe" : "ce salon";
    return kind === "media"
      ? `Les photos et vidéos partagées dans ${where} apparaîtront ici.`
      : kind === "files"
        ? `Les fichiers partagés dans ${where} apparaîtront ici.`
        : `Les liens partagés dans ${where} apparaîtront ici.`;
  },
  noMatch: (query: string) => `Rien ne correspond à « ${query} » dans ce qui est chargé.`,
  newerItems: "Éléments plus récents",
  keepLooking: "Continuer à chercher",
  lookingOlder: "Recherche dans les messages plus anciens…",
  moreFailed: "La partie suivante ne s'est pas chargée.",
  end: (scope: Scope) =>
    scope === "dm" ? "C'est tout pour cette conversation." : scope === "group" ? "C'est tout pour ce groupe." : "C'est tout pour ce salon.",

  // A row.
  showInChatFor: (name: string) => `Afficher ${name} dans la conversation`,
  openFile: (name: string) => `Ouvrir ${name}`,
  downloadFile: (name: string) => `Télécharger ${name}`,
  saveFile: (name: string) => `Enregistrer ${name}`,
  openLink: (url: string) => `Ouvrir le lien ${url}`,
  fromYou: "Toi",
  onDevice: "Sur cet appareil",
  notOnDevice: "Non téléchargé",
  waiting: "En attente…",

  // Showing a message in the chat.
  jumpMissing: "Ce message n'est plus ici.",
  jumpFailed: "Impossible d'ouvrir ce message. Réessaie.",
  jumpFurther: "Ce message est plus loin.",
  keepLoading: "Continuer le chargement",
  // The conversation, after "Show in chat" opened an older stretch of it.
  viewingOlder: "Tu regardes des messages plus anciens.",
  backToNewest: "Revenir au plus récent",
} as const;
