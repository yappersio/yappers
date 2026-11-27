// A Space's word filter and its review queue (test round 1, T34; Discord's AutoMod is the model):
// Space settings > Moderation (the rule editor and the queue of held messages), the note a held message
// wears in the timeline, and what the composer says before a send. The words never promise more than
// the filter keeps: every member's Hub applies the same signed list, but a modified app can still
// read a held message on its own device.

/** "1 word", "12 words". */
function words(count: number): string {
  const plural = new Intl.PluralRules("fr-FR").select(count);
  return plural === "one" ? `${count} mot` : `${count} mots`;
}

export const wordFilterMessages = {
  // Space settings > Moderation.
  section: {
    filterTitle: "Filtre de mots",
    filterLead:
      "Masque, retiens ou bloque des mots dans ce Space.",
    honesty:
      "Une appli modifiée peut quand même lire les messages retenus.",
    loading: "Chargement du filtre de mots",
    loadFailedTitle: "Impossible de charger le filtre",
    noPermission: "Modifier le filtre de mots nécessite la permission Modérer les messages.",

    addLabel: "Ajouter des mots",
    addPlaceholder: "spam, spam*",
    addHint:
      "Sépare par des virgules. Termine par * pour inclure les préfixes : spam* attrape spammeur.",
    addAction: "Ajouter",
    actionLabel: "Quand un message en contient un",
    actions: {
      mask: "Masquer",
      hold: "Retenir",
      block: "Bloquer",
    },
    actionHints: {
      mask: "Affiche *** à la place du mot, dans chaque message.",
      hold: "Le cache à tout le monde sauf à l'auteur et aux modérateurs jusqu'à approbation.",
      block: "Le retient, et l'appli de l'expéditeur refuse de l'envoyer.",
    },
    entryProblem: (problem: string, label = ""): string => {
      switch (problem) {
        case "empty":
          return "Tape d'abord un mot.";
        case "star":
          return "Seul un * final est autorisé, comme dans spam*.";
        case "too_long":
          return "Trop long : garde des mots courts.";
        case "control":
          return "Retire les sauts de ligne et les caractères spéciaux.";
        case "no_letter":
          return "Un mot a besoin d'au moins une lettre ou un chiffre.";
        case "duplicate":
          return `« ${label} » est déjà dans la liste.`;
        case "limit":
          return "La liste est pleine : 1 000 mots au maximum.";
        default:
          return "Ce mot ne peut pas être ajouté.";
      }
    },
    added: (count: number): string => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} mot ajouté.` : `${count} mots ajoutés.`;
    },
    groupTitle: (action: "mask" | "hold" | "block", count: number): string => {
      const name = action === "mask" ? "Masqués" : action === "hold" ? "Retenus pour vérification" : "Bloqués";
      return `${name} (${count})`;
    },
    noEntries: "Aucun mot pour l'instant. Ajoute-en ci-dessus, ou active une liste intégrée.",
    removeEntry: (label: string): string => `Retirer ${label}`,
    prefixEntry: (label: string): string => `${label}, tous les mots qui commencent par lui`,

    presetsTitle: "Listes intégrées",
    presetsLead:
      "Listes de grossièretés courantes. Leurs mots restent cachés.",
    presetNames: { english: "Liste anglaise", turkish: "Liste turque" },
    presetOff: "Désactivée",

    holdDaysLabel: "Les messages retenus attendent",
    holdDaysUnit: "jours",
    holdDaysHint:
      "Les messages retenus non approuvés sont supprimés après ce nombre de jours.",
    holdDaysRange: "Entre 1 et 90 jours.",
    holdDaysDecrement: "Un jour de moins",
    holdDaysIncrement: "Un jour de plus",

    limits: (count: number, max: number, bytes: number): string =>
      `${count} sur ${max.toLocaleString("fr-FR")} mots. Chaque mot fait au plus ${bytes} octets.`,
    save: "Enregistrer le filtre de mots",
    revert: "Annuler les changements",
    saved: "Filtre de mots enregistré.",
    nothingChanged: "Rien n'a changé.",
    saveFailed: "Impossible d'enregistrer le filtre de mots.",
    changedElsewhereTitle: "Filtre changé ailleurs",
    changedElsewhere:
      "Un autre modérateur a enregistré des changements. Recharge pour les voir ; les tiens seront perdus.",
    reload: "Recharger",
    saveConfirmTitle: "Enregistrer le filtre de mots ?",
    saveConfirmDetail: (removedWords: number, offLists: number): string => {
      const parts: string[] = [];
      if (removedWords > 0) parts.push(words(removedWords));
      if (offLists > 0) {
        const offPlural = new Intl.PluralRules("fr-FR").select(offLists);
        parts.push(offPlural === "one" ? `${offLists} liste intégrée` : `${offLists} listes intégrées`);
      }
      return `${parts.join(" et ")} cesseront d'être filtrés pour tout le monde dans ce Space.`;
    },
    saveOverwriteDetail:
      "Un autre modérateur l'a changé entre-temps. Enregistrer remplace ses changements.",
    saveConfirmAction: "Enregistrer",
    saveChanged: "Le filtre de mots a changé pendant ta décision. Rien n'a été enregistré.",

    // The queue of held messages.
    queueTitle: "Messages retenus",
    queueLead:
      "Les messages retenus attendent ici, visibles seulement par l'auteur et les modérateurs.",
    queueEmpty: "Rien n'attend de vérification.",
    queueLoading: "Chargement des messages retenus",
    queueFailedTitle: "Impossible de charger les messages retenus",
    queueRefresh: "Actualiser",
    queueTruncated: "Affichage des 200 plus récents.",
    queueChannel: (name: string): string => `#${name}`,
    queueUnknownChannel: "un salon que tu ne peux pas voir",
    queueMatched: (entries: string): string => `Correspondances : ${entries}`,
    queueReasons: (reasons: string): string => `Retenu pour : ${reasons}`,
    reasons: {
      link: "liens",
      mentions: "mentions",
      repeat: "texte répété",
      rate: "débit de messages",
    },
    queueNotReadable: "Ce message ne peut pas encore être lu sur cet appareil.",
    queueCount: (count: number): string => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} message` : `${count} messages`;
    },
    approve: "Approuver",
    approveLabel: (author: string): string => `Approuver le message de ${author}`,
    deleteHeld: "Supprimer",
    deleteLabel: (author: string): string => `Supprimer le message de ${author}`,
    approveGone: "Ce message n'attend plus de vérification.",
    approveFailed: "Impossible d'approuver le message.",
    deleteFailed: "Impossible de supprimer le message.",
    deleteConfirmTitle: "Supprimer ce message retenu ?",
    deleteConfirmDetail:
      "Il est supprimé pour tout le monde, son auteur compris. C'est irréversible.",
    deleteConfirmAction: "Supprimer le message",
    deleteGone: "Ce message a déjà disparu.",
    approved: "Message approuvé.",
    deleted: "Message supprimé.",
    selectAll: "Tout sélectionner",
    selectRow: (author: string): string => `Sélectionner le message de ${author}`,
    selectedCount: (count: number): string => `${count} sélectionnés`,
    approveSelected: "Approuver la sélection",
    deleteSelected: "Supprimer la sélection",
    approvedMany: (count: number): string => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} message approuvé.` : `${count} messages approuvés.`;
    },
    approveManyPartial: (done: number, failed: number): string =>
      `${done} approuvés, ${failed} n'ont pas pu être approuvés.`,
    deletedMany: (count: number): string => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} message supprimé.` : `${count} messages supprimés.`;
    },
    deleteManyPartial: (done: number, failed: number): string =>
      `${done} supprimés, ${failed} n'ont pas pu être supprimés.`,
    deleteManyConfirmTitle: (count: number): string => `Supprimer ${count} messages retenus ?`,
    deleteManyConfirmAction: (count: number): string => `Supprimer ${count} messages`,
    heldNotice: (count: number): string => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} message retenu` : `${count} messages retenus`;
    },
    heldNoticeReview: "Vérifier",
    heldMenuEntry: (count: number): string => `Messages retenus (${count})`,

    timeLeft: (unit: "days" | "hours" | "minutes" | "soon" | "expired", count: number): string => {
      const plural = new Intl.PluralRules("fr-FR");
      switch (unit) {
        case "days":
          return plural.select(count) === "one" ? `${count} jour restant` : `${count} jours restants`;
        case "hours":
          return plural.select(count) === "one" ? `${count} heure restante` : `${count} heures restantes`;
        case "minutes":
          return plural.select(count) === "one" ? `${count} minute restante` : `${count} minutes restantes`;
        case "soon":
          return "Moins d'une minute restante";
        case "expired":
          return "Expiré";
      }
    },
  },

  // The note under a held message in the timeline.
  note: {
    waiting: "En attente de vérification",
    forAuthor: "Toi et les modérateurs êtes les seuls à pouvoir le voir jusqu'à approbation.",
    forModerator: "Son auteur et les modérateurs sont les seuls à pouvoir le voir jusqu'à approbation.",
    matched: (entries: string): string => `Correspondances : ${entries}`,
    approve: "Approuver",
    deleteHeld: "Supprimer",
  },

  // The composer, before a send.
  composer: {
    blocked: (entries: string): string =>
      `Ce Space n'autorise pas : ${entries}. Modifie le message pour l'envoyer.`,
    heldTitle: "En attente de vérification",
    held: (entries: string): string =>
      `Un modérateur doit l'approuver avant que les autres le voient. Il contient : ${entries}.`,
  },
} as const;
