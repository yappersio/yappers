// The recovery flow and Settings > Storage's old data (design: data-recovery-mode.md). The
// backend's category labels are English data, never shown; these keys word them. A category's
// note code picks its line here; no host text is shown.
export const salvageMessages = {
  offerTitle: "Récupère tes anciennes données",
  offerStep: "Tes anciennes données sont gardées de côté. Rien n'a été supprimé.",
  offerDetail:
    "La récupération lit l'ancien dossier sans le modifier. Le dossier reste jusqu'à ce que tu le supprimes dans Réglages > Stockage.",
  recover: "Récupérer les données",
  notNow: "Pas maintenant",
  scanTitle: "Lecture de tes anciennes données",
  scanning: "Lecture de tes anciennes données…",
  scanningDetail: "L'ancien dossier est seulement lu. Cela peut prendre un instant.",
  foundTitle: "Ce que nous avons trouvé",
  foundResult: "Choisis ce qu'il faut ramener.",
  importingTitle: "Récupération de tes données",
  importingStep: (done: string) => {
    const value = Number(done.replace(/\s/g, ""));
    const plural = new Intl.PluralRules("fr-FR").select(value);
    return plural === "one" ? `${done} catégorie terminée.` : `${done} catégories terminées.`;
  },
  importingHint: "Tu peux continuer à utiliser Yappers pendant que ça tourne.",
  importSelected: "Récupérer la sélection",
  requiredLabel: "Requis",
  stateAvailable: "Disponible",
  stateRecovered: "Récupéré",
  stateNotImported: "Non récupéré",
  stateFailed: "Impossible à récupérer",
  stateAnotherVersion: "Écrit par une autre version, illisible",
  stateUnreadable: "Impossible à lire",
  stateNotFound: "Introuvable dans les anciennes données",
  noteAccountAlreadyRestored: "Déjà sur cet appareil",
  noteDatabaseUnreadable: "L'ancienne base de données n'a pas pu être lue",
  noteFileIndexUnreadable: "L'ancienne liste de fichiers n'a pas pu être lue",
  noteFileStoreMissing: "Les anciens fichiers sont manquants",
  noteReissuedAfterDeviceChange: "Réémis automatiquement",
  stateNeedsAccountKey: "Nécessite la clé du compte",
  stateNeedsOldDeviceKey: "Nécessite l'ancienne clé de l'appareil",
  stateAfterAccountRestored: "Après la restauration du compte",
  stateRead: (count: string) => `Lus : ${count}`,
  stateDamaged: (count: string) => `${count} lignes endommagées seront ignorées`,
  stateSkipped: (count: string) => `Ignorés : ${count}`,
  categoryKeys: "Clés du compte et des appareils",
  categoryProfile: "Profil",
  categoryFriends: "Amis",
  categoryBlocks: "Personnes bloquées et ignorées",
  categorySpaces: "Spaces",
  categoryDmHistory: "Historique des messages privés",
  categoryBackupBuddies: "Amis de sauvegarde",
  categoryHeldCopies: "Sauvegardes que tu gardes pour tes amis",
  categorySettings: "Réglages",
  categorySentFiles: "Fichiers que tu as envoyés",
  passwordLabel: "Ancien mot de passe d'appli",
  passwordDescription: "Le mot de passe qui protégeait les anciennes données sur cet appareil.",
  rootMissingTitle: "La clé du compte n'est pas sur cet appareil",
  rootMissingDetail:
    "Cet appareil a sa propre clé, mais la clé du compte n'a jamais été stockée ici. Restaure le compte avec tes mots de récupération ou associe un autre appareil.",
  rootMissingLocal: "Seuls les réglages peuvent être récupérés jusque-là.",
  rootMissingAccount: "Les messages, les fichiers et les réglages peuvent encore être récupérés.",
  skip: "Passer",
  skipTitle: "Arrêter la récupération ?",
  skipDetail:
    "Tes anciennes données restent dans leur dossier. Tu pourras les récupérer plus tard dans Réglages > Stockage.",
  skipConfirm: "Arrêter la récupération",
  keepRecovering: "Continuer la récupération",
  doneTitle: "Récupération terminée",
  doneLead: "Tes anciennes données sont gardées dans un dossier séparé jusqu'à ce que tu le supprimes.",
  openSettings: "Ouvrir Réglages > Stockage",
  summary: (read: string, damaged: string, skipped: string): string => {
    const readValue = Number(read.replace(/\s/g, ""));
    const damagedValue = Number(damaged.replace(/\s/g, ""));
    const skippedValue = Number(skipped.replace(/\s/g, ""));
    const plural = new Intl.PluralRules("fr-FR");
    const parts = [plural.select(readValue) === "one" ? `${read} élément récupéré.` : `${read} éléments récupérés.`];
    if (damaged !== "0") {
      parts.push(plural.select(damagedValue) === "one" ? `${damaged} ligne endommagée ignorée.` : `${damaged} lignes endommagées ignorées.`);
    }
    if (skipped !== "0") {
      parts.push(plural.select(skippedValue) === "one" ? `${skipped} élément ignoré.` : `${skipped} éléments ignorés.`);
    }
    return parts.join(" ");
  },
  failedTitle: "La récupération s'est arrêtée",
  retryRemaining: "Réessayer",
  stoppedTitle: "La récupération s'est arrêtée",
  stoppedLead:
    "Tes anciennes données sont toujours gardées de côté. Tu pourras les récupérer plus tard dans Réglages > Stockage.",
  unavailableTitle: "Aucune ancienne donnée trouvée",
  unavailableLead: "Il n'y a aucun dossier d'anciennes données à récupérer sur cet appareil.",
  failureGeneric: "La récupération n'a pas pu aboutir. Réessaie.",
} as const;
