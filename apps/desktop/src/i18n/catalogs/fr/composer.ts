/**
 * Writing a message (test round 1, wave 4, the composer lane): the "Replying to" strip and the Reply
 * actions (T20), the @mention list (T22), pasted and dropped files and a long text sent as a file
 * (X4), and the emoji picker (B4). The Space and direct-message composers share all of it. The
 * refusals of a paste or a drop (`space_attachment_paste_too_large` and the others) are the file
 * errors' own, in `scopedSpaces.errorMessage`.
 */
const EMOJI_CATEGORY_LABELS: Readonly<Record<string, string>> = {
  "smileys-emotion": "Émoticônes et émotions", "people-body": "Personnes et corps",
  component: "Composants", "animals-nature": "Animaux et nature", "food-drink": "Nourriture et boissons",
  "travel-places": "Voyages et lieux", activities: "Activités", objects: "Objets",
  symbols: "Symboles", flags: "Drapeaux",
};

export const composerMessages = {
  // A reply (T20).
  reply: "Répondre",
  replyingTo: (name: string) => `Réponse à ${name}`,
  replyingToSelf: "Tu te réponds à toi-même",
  replyAttachment: "Pièce jointe",
  cancelReply: "Annuler la réponse",
  replyKeyEscape: "Échap",
  replyHintCancel: "pour annuler",
  /** Read out when a reply begins. */
  replyStarted: (name: string) => `Réponse à ${name}. Tape ta réponse.`,
  replyStartedToSelf: "Tu te réponds à toi-même. Tape ta réponse.",
  /** A reply asked for while an edit with unsaved changes is open. */
  replyDropsEditTitle: "Abandonner tes modifications ?",
  replyDropsEditDescription:
    "Répondre ferme la modification et abandonne tes changements.",
  replyDropsEditConfirm: "Abandonner et répondre",

  // Discarding a message that failed to send (the last UI step).
  discardSendTitle: "Abandonner ce message ?",
  discardSendDetail:
    "Il n'a pas été envoyé et n'a pas d'autre copie. C'est irréversible.",
  discardSendConfirm: "Abandonner le message",
  discardSendFailed: "Impossible d'abandonner. Réessaie d'abandonner ce message.",
  discardSendPending: "Abandon du message…",
  discardSendRetry: "Réessayer d'abandonner",
  discardSendChanged: "Ce message a changé pendant ta décision.",

  // Mentions (T22).
  mentionListLabel: "Personnes que tu peux mentionner",
  channelListLabel: "Salons que tu peux mentionner",
  mentionOnline: "En ligne",
  emojiSuggestionLabel: "Suggestions d'émojis",

  // Kept sends this version cannot read, offered for discard when they fill the device's waiting
  // messages (`composer/unreadableSends.ts`).
  unreadableSends: {
    title: (count: number) =>
      count === 1 ? "1 message enregistré est illisible pour cette version" : `${count} messages enregistrés sont illisibles pour cette version`,
    description: "Ils occupent la place où les nouveaux messages sont gardés jusqu'à leur envoi. Supprime-les pour envoyer le tien.",
    discard: "Les supprimer",
    discarded: "Place libérée. Renvoie ton message.",
    discardFailed: "Ils n'ont pas pu être supprimés. Réessaie.",
  },

  // Files that are pasted or dropped (X4, B4).
  attachmentWaiting: "Réessaie ou abandonne d'abord le message en échec. Tes fichiers et ta légende sont toujours là.",
  preparingFile: "Préparation du fichier",
  filesBusy: "Une autre action sur un fichier est encore en cours. Réessaie dans un instant.",
  // A file whose author, location or dates could not be removed before sending.
  unstrippedAttachments: {
    title: "Impossible de retirer les détails de ce fichier. L'envoyer tel quel ?",
    description: (names: string) => `${names} peut encore montrer qui l'a créé, d'où il vient et quand.`,
    confirmLabel: "Envoyer tel quel",
  },
  // The hidden "/send-diags" (test 0.0.1 #68): the diagnostics and the log as one file in the tray.
  sendDiagnostics: {
    title: "Ajouter tes diagnostics à cette conversation ?",
    description: "Le rapport de l'appli et le journal récent rejoignent le message en un seul fichier. Les clés et le texte des messages n'y figurent jamais.",
    confirmLabel: "Ajouter le fichier",
  },
  // The hidden "/perf-diags" (test 0.0.1, m6): a timed tour of every look, its report in the tray.
  perfDiagnostics: {
    title: "Mesurer la fluidité des animations de l'appli ?",
    description: "Pendant environ deux minutes, l'appli parcourt elle-même toutes les ambiances et leurs pages principales, puis ajoute un rapport à cette conversation. Il ne contient ni noms ni messages.",
    confirmLabel: "Démarrer",
    progressTitle: "Mesure en cours",
    cancel: "Arrêter",
    cancelled: "Mesure arrêtée",
    saved: "Rapport enregistré",
    failed: "Impossible de terminer la mesure",
  },
  filesNotWhileEditing: "Impossible d'ajouter des fichiers pendant que tu modifies un message.",
  dropTitle: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one"
      ? "Dépose le fichier pour l'ajouter à ton message"
      : `Dépose ${count} fichiers pour les ajouter à ton message`;
  },
  dropHint: (max: number) => `Un message peut contenir jusqu'à ${max} fichiers`,

  // A long text pasted into the composer.
  longTextTitle: "Envoyer ce texte comme fichier ?",
  longTextDescription: (characters: string) =>
    `Ton message ferait ${characters} caractères.`,
  longTextDescriptionOverLimit: (characters: string, limit: string) =>
    `Cela fait ${characters} caractères, au-delà de la limite de ${limit}. Envoie-le comme fichier.`,
  /** A message limit as a phrase, for the prompt that says a text is over it. */
  limitCharacters: (count: string) => `${count} caractères`,
  longTextPreviewLabel: "Début du texte",
  sendAsFile: "Envoyer comme message.txt",
  keepAsText: "Garder en texte",
  dontPaste: "Ne pas coller",

  // The emoji picker (B4).
  emojiButton: "Émoji",
  emojiPickerLabel: "Sélecteur d'émojis",
  emojiSearchLabel: "Rechercher un émoji",
  emojiSearchPlaceholder: "Rechercher un émoji",
  emojiClearSearch: "Effacer la recherche",
  emojiRecent: "Utilisés récemment",
  emojiAll: "Tous les émojis",
  emojiResults: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} émoji` : `${count} émojis`;
  },
  emojiNone: "Aucun émoji ne correspond.",
  emojiLoading: "Chargement des émojis\u2026",
  emojiLoadFailed: "Impossible de charger les émojis.",
  emojiRetry: "Réessayer les émojis",
  emojiCategories: "Catégories d'émojis",
  emojiCategoryLabel: (key: string) => EMOJI_CATEGORY_LABELS[key] ?? key,
  emojiTone: "Couleur de peau",
  emojiToneLabels: ["Couleur par défaut", "Peau claire", "Peau moyennement claire", "Peau moyenne",
    "Peau moyennement foncée", "Peau foncée"] as const,
  emojiVariantsTitle: (name: string) => `Variantes de ${name}`,
  emojiBack: "Retour aux émojis",
  pickEmoji: (name: string) => `Ajouter ${name}`,
} as const;
