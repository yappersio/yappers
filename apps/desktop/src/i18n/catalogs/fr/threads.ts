/** Threads and forum channels (docs/design/threads.md). */
type AgoUnit = "m" | "h" | "d";

export const threadsMessages = {
  createThread: "Créer un fil",
  openThread: "Ouvrir le fil",
  threadReplies: (count: number): string => (count === 1 ? "1 réponse" : `${count} réponses`),
  threadNoReplies: "Aucune réponse pour l'instant",
  threadLastReply: (count: number, ago: string): string =>
    `${count === 1 ? "1 réponse" : `${count} réponses`} · dernière réponse ${ago}`,
  threadSummaryLabel: (title: string): string => `Ouvrir le fil : ${title}`,
  threadStarted: "a lancé un fil",
  threadSeparator: " · ",
  threadSeeAll: "Voir tous les fils",
  threadAgoNow: "à l'instant",
  threadAgo: (count: number, unit: AgoUnit): string =>
    `${count} ${unit === "m" ? "min" : unit === "h" ? "h" : "j"}`,
  threadMediaPreview: "A envoyé une pièce jointe",

  threadsTitle: "Fils",
  threadsOpen: "Fils",
  threadsTabsLabel: "État du fil",
  threadsTabActive: "Actifs",
  threadsTabArchived: "Archivés",
  threadsEmptyActive: "Aucun fil actif. Lance-en un pour discuter tranquillement.",
  threadsEmptyArchived: "Rien d'archivé pour l'instant.",
  threadsLoading: "Chargement des fils…",
  threadsErrorTitle: "Les fils ne se sont pas chargés",
  threadsRetry: "Réessayer",
  threadsListLabel: (channelName: string): string => `Fils dans ${channelName}`,
  newThread: "Nouveau fil",
  threadUnread: (count: number): string =>
    count === 1 ? "1 message non lu" : `${count} messages non lus`,
  threadBadgeLocked: "Verrouillé",
  threadBadgeHidden: "Masqué",
  threadBadgeFollowing: "Suivi",
  threadUnhideAction: "Afficher",

  sidebarThreadLabel: (title: string): string => `Fil : ${title}`,
  sidebarMoreThreads: (count: number): string => (count === 1 ? "1 fil de plus" : `${count} fils de plus`),

  threadPanelTitle: "Fil",
  threadClose: "Fermer le fil",
  threadOpenFull: "Ouvrir en grand",
  threadBackToChannel: "Retour au salon",
  threadActions: "Actions du fil",
  threadJoin: "Rejoindre",
  threadLeave: "Quitter",
  threadRename: "Renommer le fil",
  threadArchive: "Archiver le fil",
  threadUnarchive: "Désarchiver",
  threadLock: "Verrouiller le fil",
  threadUnlock: "Déverrouiller le fil",
  threadHide: "Masquer le fil",
  threadUnhide: "Afficher le fil",
  threadHideForMe: "Masquer pour moi",
  threadAutoArchive: "Archivage automatique",
  threadAutoArchiveOption: (value: "1h" | "24h" | "3d" | "1w"): string => {
    switch (value) {
      case "1h":
        return "Après 1 heure";
      case "24h":
        return "Après 24 heures";
      case "3d":
        return "Après 3 jours";
      case "1w":
        return "Après 1 semaine";
    }
  },
  threadsHeaderUnread: "Messages non lus dans les fils suivis",
  threadStartedFrom: "Lancé depuis ce message",
  threadPostLabel: "Message d’origine",
  threadEmpty: "Aucune réponse pour l'instant. Dis quelque chose.",
  threadLoading: "Chargement du fil…",
  threadErrorTitle: "Le fil ne s'est pas chargé",
  threadGone: "Ce fil n'est plus disponible.",
  threadArchivedNotice: "Ce fil est archivé.",
  threadLockedNotice: "Ce fil est verrouillé.",
  threadNoReplyAccess: "Tu ne peux pas répondre dans ce fil.",
  threadComposerPlaceholder: (title: string): string => `Répondre dans ${title}`,
  threadTimelineLabel: (title: string): string => `Messages dans ${title}`,

  threadCreateTitle: "Créer un fil",
  threadRenameTitle: "Renommer le fil",
  threadNameLabel: "Nom du fil",
  threadCreateSubmit: "Créer",
  threadRenameSubmit: "Enregistrer",
  threadNameRequired: "Donne un nom au fil.",
  threadFirstMessageLabel: "Premier message",

  threadHideConfirmTitle: "Masquer ce fil pour tout le monde ?",
  threadHideConfirmDetail: "Les membres ne le voient plus. Les modérateurs peuvent le réafficher.",
  threadHideConfirm: "Masquer le fil",
  threadHiddenForMe: "Fil masqué pour toi",
  threadUndo: "Annuler",
  threadActionFailed: "Ça n'a pas marché",

  forumPostsLabel: (channelName: string): string => `Publications dans ${channelName}`,
  forumNewPost: "Nouvelle publication",
  forumSortLabel: "Trier les publications",
  forumSortActivity: "Activité récente",
  forumSortCreated: "Plus récentes d'abord",
  forumTagFilterLabel: "Filtrer par étiquette",
  forumAllTags: "Toutes",
  forumEmpty: "Aucune publication pour l'instant. Écris la première.",
  forumNoMatch: "Aucune publication avec cette étiquette.",
  forumLoading: "Chargement des publications…",
  forumErrorTitle: "Les publications ne se sont pas chargées",
  forumPostBy: (author: string): string => `par ${author}`,
  forumPostLabel: (title: string): string => `Ouvrir la publication : ${title}`,
  forumLastActivity: (ago: string): string => `activité : ${ago}`,
  forumUnknownTag: "Étiquette",

  forumPostDialogTitle: "Nouvelle publication",
  forumPostTitleLabel: "Titre",
  forumPostBodyLabel: "Publication",
  forumPostTagsLabel: "Étiquettes",
  forumPostTagsHint: (max: number): string => `Choisis-en jusqu'à ${max}.`,
  forumPostTagRequired: "Choisis au moins une étiquette.",
  forumPostTitleRequired: "Donne un titre à la publication.",
  forumPostBodyRequired: "Écris d'abord quelque chose.",
  forumPostSubmit: "Publier",

  forumTagsTab: "Étiquettes",
  forumTagsHeading: "Étiquettes de publication",
  forumTagsHint: "Les étiquettes aident à retrouver les publications. Jusqu'à 20.",
  forumTagsLoading: "Chargement des étiquettes…",
  forumTagsErrorTitle: "Les étiquettes ne se sont pas chargées",
  forumTagNameLabel: "Nom de l'étiquette",
  forumTagEmojiLabel: "Émoji",
  forumTagAdd: "Ajouter une étiquette",
  forumTagRemove: (name: string): string => `Retirer l'étiquette ${name}`,
  forumTagsRequire: "Chaque publication a besoin d'une étiquette",
  forumTagsSave: "Enregistrer les étiquettes",
  forumTagsSaved: "Étiquettes enregistrées",
  forumTagsEmpty: "Aucune étiquette pour l'instant.",
} as const;
