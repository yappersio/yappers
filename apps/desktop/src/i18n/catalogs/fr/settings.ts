import { commandErrorMessage } from "../../commandErrors";
import type { ContentResourceSettings } from "../../../bridge/backend";

export const settingsMessages = {
  exportLogs: "Exporter les journaux",
  exportLogsDescription: "Journaux récents de l'appli pour le dépannage.",
  exportLogsAction: "Enregistrer le ZIP",
  logsExported: "Journaux exportés.",
  blockedPeople: "Personnes bloquées",
  tabGeneral: "Général",
  tabPreviews: "Aperçus",
  tabLockBackup: "Verrouillage et sauvegarde",
  tabLooks: "Styles",
  tabSharing: "Partage",
  tabData: "Données",
  tabAlerts: "Alertes",
  tabSounds: "Sons",
  tabServer: "Ton serveur",
  tabLicences: "Licences",
  tabLimits: "Limites",
  pokes: {
    title: "Pics",
    description: "Un petit pic entre amis connectés en même temps.",
    toggle: "Recevoir des pics",
    toggleDescription:
      "Tes amis pourront alors t'envoyer un pic quand vous êtes tous les deux en ligne. Désactivé par défaut.",
    selfOffHint: "Active-le pour piquer les amis qui l’ont aussi activé.",
    failedTitle: "Enregistrement impossible.",
    failed: "Le choix n'a pas changé. Réessaie.",
  },
  downloadsTitle: "Téléchargements",
  downloadsDm: "Message privé",
  downloadsRefresh: "Actualiser",
  downloadsEmpty: "Aucun fichier sur cet appareil pour l'instant.",
  downloadsPartial: "Certaines conversations n'ont pas pu être lues. Actualise pour réessayer.",
  downloadsSentByYou: "Envoyé par toi",
  downloadsRemove: "Retirer",
  downloadsRemoveTitle: "Retirer de cet appareil ?",
  downloadsConfirm: "Les autres ne pourront plus le télécharger depuis toi.",
  downloadsChanged: "Ce fichier ou ta session a changé. Actualise et réessaie.",
  downloadsRemoved: "Fichier retiré de cet appareil.",
  downloadsRemoveAll: "Tout retirer",
  downloadsRemoveAllTitle: "Retirer tous les fichiers de cet appareil ?",
  downloadsRemoveAllConfirm: "Les fichiers que tu as envoyés restent. Les autres ne pourront plus télécharger le reste depuis toi.",
  downloadsRemovedAll: (removed: number, kept: number): string => {
    const plural = new Intl.PluralRules("fr-FR");
    const removedText = plural.select(removed) === "one" ? `${removed} retiré` : `${removed} retirés`;
    const keptText = plural.select(kept) === "one" ? "reste" : "restent";
    return kept > 0
      ? `${removedText}, ${kept} en cours d'utilisation ${keptText}.`
      : `${removedText}.`;
  },
  cacheTitle: "Cache",
  cacheEmpty: "Rien à effacer.",
  cacheClear: "Vider le cache",
  cacheConfirmTitle: "Vider le cache ?",
  cacheConfirm: (size: string): string =>
    `Retire ${size} de fichiers de Space des autres de cet appareil. Les fichiers des messages privés et tes propres envois restent.`,
  cacheCleared: (size: string, kept: number): string => {
    const verb = new Intl.PluralRules("fr-FR").select(kept) === "one" ? "reste" : "restent";
    return kept > 0
      ? `Espace libéré : ${size}, ${kept} en cours d'utilisation ${verb}.`
      : `Espace libéré : ${size}.`;
  },
  cacheKeptReasons: (reasons: { otherOwner: number; mirrored: number; failed: number }): string =>
    `Conservés : ${[reasons.otherOwner > 0 ? `${reasons.otherOwner} détenus par un autre propriétaire` : "", reasons.mirrored > 0 ? `${reasons.mirrored} dans un Space en miroir` : "", reasons.failed > 0 ? `${reasons.failed} n’ont pas pu être retirés` : ""].filter((part) => part !== "").join(", ")}.`,
  downloadsError: (code: string) =>
    code === "download_held"
      ? "Ce fichier est en cours d'utilisation. Réessaie plus tard."
      : code === "download_sent_by_you"
        ? "Les fichiers que tu as envoyés sont gardés sur cet appareil."
        : code === "download_changed"
          ? "Ce fichier ou ta session a changé. Actualise et réessaie."
          : "L'opération sur le fichier n'a pas pu aboutir. Actualise et réessaie.",
  accountBackupImport: "Importer une sauvegarde",
  accountBackupImporting: "Importation…",
  accountBackupImportConfirmTitle: "Importer un fichier de sauvegarde ?",
  accountBackupImportConfirm:
    "Fusionne les amis, les Spaces, les blocages et le profil. Les réglages viennent de la sauvegarde.",
  accountBackupImportConfirmLabel: "Choisir un fichier",
  accountBackupImported: (contacts: number, spaces: number, blocks: number, waiting: number, failed: number) => {
    const plural = new Intl.PluralRules("fr-FR");
    const friends = plural.select(contacts) === "one"
      ? `${contacts} ami restauré` : `${contacts} amis restaurés`;
    const blocked = plural.select(blocks) === "one" ? `${blocks} blocage` : `${blocks} blocages`;
    return `Sauvegarde importée : ${friends}, ${waiting} en attente d'amis, ${failed} non vérifiés ; ${spaces} Spaces, ${blocked}.`;
  },
  accountBackupImportLeft: "Certains éléments apparaîtront quand tes amis ou tes appareils se synchroniseront.",
  accountBackupImportOlder:
    "Cette copie est plus ancienne que ta sauvegarde la plus récente, tes réglages ont donc été conservés.",
  accountBackupSettingsSkipped: "Certains réglages ne se sont pas appliqués. Redéfinis-les dans les réglages.",
  accountBackupImportRestart: "Redémarrer pour appliquer",
  accountBackupImportFailed: (code: string) =>
    commandErrorMessage("fr", code, "settings.accountBackupImportFailed"),
  accountBackupPendingImport: "Un import de sauvegarde attend d'être terminé.",
  accountBackupFinishImport: "Terminer l'importation",
  accountBackupDiscardSkipped: "Une sauvegarde précédente et ses messages sont en attente. Terminez l’importation pour les conserver ou supprimez la copie enregistrée et importez le nouveau fichier.",
  accountBackupReplaceSkipped: "Supprimer et importer le nouveau fichier",
  accountBackupPartialHistory: (entries: number, imported: number, refused: number) =>
    `L’historique des messages est incomplet. Sur ${entries} éléments vérifiés, ${imported} ont été ajoutés et ${refused} ignorés. Vous pouvez relancer l’importation.`,
  accountBackupDiscardHistory: "Supprimer la copie en attente",
  accountBackupDiscardHistoryWarning: "La sauvegarde enregistrée et les messages en attente d’importation seront supprimés. Les messages déjà restaurés seront conservés.",
  accountBackupFriendsToggle: "Sauvegarder avec des amis",
  accountBackupFriendsOffTitle: "Arrêter les sauvegardes entre amis ?",
  accountBackupFriendsOffDescription:
    "La désactivation arrête le partage des sauvegardes sur cet appareil. Signer une demande de révocation supprime la sauvegarde de cet ami et les preuves de vérification sur cet appareil. La réception de la demande et la suppression des copies distantes ne peuvent pas être confirmées.",
  accountBackupWarnings: {
    importUnavailable: "Impossible de lire l’importation en attente. Tu peux toujours modifier les paramètres de sauvegarde.",
    more: "Afficher plus d’amis",
    unsigned: "Certaines demandes de révocation attendent encore ta signature.",
    unconfirmed: "Demandes signées. La réception et la suppression des copies distantes restent à confirmer.",
    partial: "Sauvegarde partielle enregistrée. Certaines données manquent. Garde ta sauvegarde précédente.",
    partialUnconfirmed: "Certaines données manquent et l’enregistrement n’a pas pu être confirmé. Garde ta sauvegarde précédente.",
  },
  accountBackupFriendsOffConfirm: "Désactiver",
  accountBackupBuddiesTitle: "Amis de sauvegarde",
  accountBackupBuddiesDescription: "Des amis de confiance gardent chacun la sauvegarde chiffrée de l'autre.",
  accountBackupHeldTotal: (friends: number, size: string) => {
    const plural = new Intl.PluralRules("fr-FR").select(friends);
    return plural === "one"
      ? `Tu gardes la sauvegarde de ${friends} ami (${size}).`
      : `Tu gardes les sauvegardes de ${friends} amis (${size}).`;
  },
  accountBackupWaitingUnlock: "La clé de ton compte est verrouillée. Choisis « Sauvegarder maintenant » et saisis le mot de passe de l’application si nécessaire.",
  accountBackupFinishPrompt: "L’importation d’une sauvegarde reste à terminer.",
  accountBackupNoFriends: "Ajoute des amis pour choisir des amis de confiance.",
  accountBackupBuddyVerified: (ago: string) => `Protection vérifiée ${ago}`,
  accountBackupBuddyVerifiedNow: "Protection vérifiée à l'instant",
  accountBackupBuddyMutual: (name: string) => `${name} gardera ta sauvegarde ; pas encore vérifiée`,
  accountBackupBuddyWaiting: (name: string) => `En attente que ${name} te fasse confiance en retour`,
  accountBackupBuddyTrustsYou: (name: string) => `${name} t'a demandé d'être amis de confiance`,
  accountBackupBuddyHolding: (size: string) => `Tu gardes sa sauvegarde (${size})`,
  accountBackupBuddyFailed: (code: string) =>
    commandErrorMessage("fr", code, "settings.accountBackupBuddyFailed"),
  accountBackupBackUpNow: "Sauvegarder maintenant",
  accountBackupBackingUp: "Sauvegarde…",
  accountBackupLast: (when: string) => `Dernière sauvegarde ${when}`,
  accountBackupNone: "Aucune sauvegarde pour tes amis pour l'instant.",
  accountBackupJustNow: "à l'instant",
  accountBackupUnverified: "Aucun ami de confiance n'a vérifié ta sauvegarde depuis 14 jours.",
  accountBackupTitle: "Sauvegarde du compte",
  accountBackupWarning: "Ce n'est pas une garantie. Pour être sûr, exporte une copie ou associe un autre appareil.",
  accountBackupPassword: "Mot de passe d'appli",
  accountBackupPasswordTitle: "Mot de passe d'appli",
  accountBackupPasswordReason: "Pour protéger la sauvegarde de ton compte.",
  accountBackupPasswordContinue: "Continuer",
  accountBackupRevealPassword: "Afficher le mot de passe",
  accountBackupExport: "Exporter la sauvegarde",
  accountBackupSaving: "Exportation…",
  accountBackupSaved: (destination: string) => `Sauvegarde du compte enregistrée dans ${destination}`,
  accountBackupDurabilityUnconfirmed: (destination: string) =>
    `Sauvegarde enregistrée dans ${destination}, mais l'enregistrement n'a pas pu être confirmé.`,
  accountBackupFailed: (code: string) =>
    commandErrorMessage("fr", code, "settings.accountBackupFailed"),

  routeTitle: "Réglages",
  autoDownloadTitle: "Téléchargements automatiques",
  autoDownloadPhotos: "Photos",
  autoDownloadEveryone: "De tout le monde",
  autoDownloadTrusted: "Amis et mes Spaces",
  autoDownloadWifi: "Uniquement en Wi-Fi",
  autoDownloadNever: "Jamais",
  autoDownloadOtherFiles: "Vidéos et fichiers",
  autoDownloadOnTap: "Quand tu appuies",
  mobileDataStorage: "Données et stockage",
  changeSection: "Changer de section de réglages",
  groupAccount: "Compte",
  groupExperience: "Ambiance",
  groupNetwork: "Réseau",
  groupSystem: "Système",
  sectionProfile: "Profil",
  sectionAccounts: "Comptes",
  sectionAppearance: "Apparence",
  sectionLanguage: "Langue",
  sectionChat: "Discussion",
  sectionPrivacy: "Confidentialité",
  sectionActivity: "Activité",
  sectionContribution: "Partage de fichiers",
  sectionStorage: "Stockage",
  sectionNetwork: "Relais",
  sectionDevices: "Appareils",
  sectionDiagnostics: "Diagnostics",
  sectionAbout: "À propos",
  sectionHelp: "Aide",
  sectionWorkspaces: "Canvas",
  sectionVoice: "Voix et audio",
  sectionStickers: "Stickers",
  sectionBots: "Bots",
  chatTitle: "Discussion",
  languageSectionTitle: "Langue",
  languagePickerLabel: "Langue de l'appli",
  languageSystem: (resolved: string): string => `Langue du système (${resolved})`,
  languageNames: {
    en: "Anglais",
    tr: "Turc",
    de: "Allemand",
    es: "Espagnol",
    fr: "Français",
    "pt-BR": "Portugais (Brésil)",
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

  profileAccountId: "L'ID de ton compte",
  profileAccountIdCopy: "Copier l'ID du compte",
  profileAccountIdCopied: "ID du compte copié",
  profileAccountIdCopyFailed: "Impossible de copier. Sélectionne l'ID et copie-le.",
  profileBanner: "Bannière",
  profileSaved: "Profil enregistré sur cet appareil.",
  profileSavedOffline: "Partagé quand tu seras de nouveau en ligne.",
  profileRefreshPending: "Ton profil a peut-être été enregistré. Affichage de la dernière version.",
  profileRefreshFailed: "Ton profil a peut-être été enregistré, mais il n'a pas pu être actualisé.",
  profileStale: "Le profil a changé pendant que ce brouillon était ouvert. Réinitialise le brouillon avant d'enregistrer.",
  resetDraft: "Réinitialiser le brouillon",
  /** The save bar of a section whose draft differs from what is saved. */
  unsavedChanges: "Modifications non enregistrées",
  discardChanges: "Abandonner",
  statusNotPresence: "Affiché aux amis, ce n'est pas ton statut en ligne.",
  appearanceTitle: "Apparence",
  renderingTitle: "Rendu",
  material: "Matière",
  materialGlass: "Verre",
  materialTinted: "Teinté",
  materialSolid: "Uni",

  motion: "Animations",
  motionSystem: "Système",
  motionFull: "Complètes",
  motionReduced: "Réduites",
  portals: "Transitions de portail",
  portalsFull: "Complètes",
  portalsQuick: "Rapides",
  portalsOff: "Désactivées",
  playPreview: "Lire",
  portalPreviewLabel: "Aperçu du portail",
  ambientEffects: "Effets d'ambiance",
  ambientOn: "Activés",
  ambientLow: "Faibles",
  ambientOff: "Désactivés",

  density: "Densité",
  densityComfortable: "Confortable",
  densityCompact: "Compacte",
  appIconMatch: "Icône assortie à l'apparence",
  appIconMatchDescription: "L'icône de l'écran d'accueil suit l'apparence active.",
  relayLabels: "Libellés des onglets",

  homePlace: "Lieu d'accueil",

  keepChanges: "Garder les changements",
  cancelPreview: "Annuler l'aperçu",
  /** The bar that keeps a previewed look (THEME2). */
  previewBarLabel: "Aperçu",
  previewNote: "Tu prévisualises des changements. Garde-les, sinon ils sont annulés quand tu quittes.",
  resetAppearance: "Réinitialiser l'apparence",
  resetAppearanceConfirmTitle: "Réinitialiser l'apparence ?",
  resetAppearanceConfirmBody:
    "Cela remet tous les réglages d'apparence de cet appareil à leurs valeurs par défaut.",
  resetAppearanceConfirmAction: "Réinitialiser",
  appearanceSaveError: "Impossible d'enregistrer l'apparence sur cet appareil.",
  privacyTitle: "Identité et confidentialité",
  receiptsTitle: "Accusés de réception",
  receiptsDescription: "Comment tes contacts savent ce que tu as reçu et lu.",
  readReceipts: "Accusés de lecture",
  readReceiptsDescription:
    "Montre quand tu as lu des messages. Désactivé, tu n'envoies ni ne vois d'accusés de lecture.",
  receiptsLoadFailed: "Ce réglage n'a pas pu être chargé.",
  receiptsSaveFailed: "Ce changement n'a pas été enregistré. Réessaie.",

  contributionTitle: "Partage de fichiers",
  contributionDescription: "La part des fichiers des autres que cet appareil garde et partage.",
  contributionSaved: "Réglages de partage enregistrés.",
  contributionRefreshPending: "Les réglages ont peut-être été enregistrés. Affichage des dernières valeurs.",
  voiceTitle: "Voix et audio",

  voiceKeyboardTitle: "Clavier",
  aboutTitle: "À propos et diagnostics",
  quitTitle: "Quitter",
  quitHint: "Quand tu fermes la fenêtre, Yappers reste ouvert pour les messages et les appels.",
  quitAction: "Quitter Yappers",
  windowsStartupTitle: "Démarrage",
  startWithWindows: "Démarrer avec Windows",
  windowsStartupFailed: "Impossible de lire ou de modifier le démarrage avec Windows. Réessaie.",
  schemaVersion: "Version du format de données",
  supportedSchemaVersion: "Format pris en charge le plus récent",
  storeOpen: "Données locales ouvertes",
  contentDegraded: "Le stockage des fichiers a des problèmes",
  coarseNetwork: "Réseau",
  fontsTitle: "Polices",
  fontLicensesTrigger: "Licences des polices (OFL)",
  iconsTitle: "Icônes",
  /** `authors` is the artists' names joined into a list, `site` and `license` the library's. */
  iconsCredit: (authors: string, site: string, license: string) =>
    `Icônes de ${authors}, depuis ${site} (${license})`,
  iconLicenseTrigger: "Licence des icônes (CC BY 3.0)",
  emojiCreditTitle: "Émojis",
  emojiGraphicsCredit:
    "Illustrations Twemoji par Twitter et ses contributeurs, maintenues par jdecked/twemoji, sous Creative Commons Attribution 4.0 (CC BY 4.0). Source : github.com/jdecked/twemoji. Licence : creativecommons.org/licenses/by/4.0/.",
  emojiDataCredit:
    "Données d'émojis par Emojibase (MIT), avec les annotations Unicode CLDR sous licence Unicode v3. Illustrations et données sont intégrées localement.",
  emojiLicenseTrigger: "Sources et licences des émojis",
  noiseCreditTitle: "Suppression du bruit",
  noiseCredit:
    "La suppression du bruit par IA utilise RNNoise, de Jean-Marc Valin, Mozilla et la Xiph.Org Foundation, via la bibliothèque nnnoiseless de Joe Neeman (BSD-3-Clause).",
  noiseLicenseTrigger: "Licence RNNoise",
  stickersCreditTitle: "Stickers",
  stickersCredit: (pack: string, author: string, license: string) => `${pack} : par ${author}, ${license}`,
  soundsCreditTitle: "Sons d'interface",
  soundsCredit:
    "Les sons d'interface sont synthétisés avec une copie adaptée de Cuelume, de Daniel Belyi, un ensemble sélectionné de sons d'interaction Web Audio (MIT).",
  soundsLicenseTrigger: "Licence des sons (MIT)",
  yes: "Oui",
  no: "Non",
  sharingTitle: "Partage",
  usageTitle: "Utilisation",
  storageTitle: "Stockage",
  storageFile: "Fichier de stockage",
  storageLastCleanup: "Dernier nettoyage",
  storageResultNever: "Pas encore lancé",
  storageResultStarted: "Interrompu la dernière fois",
  storageResultCompacted: (when: string): string => `Compacté ${when}`,
  storageResultTooLarge: "Trop volumineux pour le nettoyage automatique",
  storageResultNotWorth: "Aucun nettoyage nécessaire",
  storageFreeUp: "Libérer de l'espace",
  storageFreeUpDetail: "Récupère l'espace inutilisé au démarrage de Yappers.",
  storageCompactionQueued: "Le nettoyage se lancera au prochain démarrage de Yappers.",
  storageRequested: "Demandé",
  storageRestartNow: "Redémarrer maintenant",
  storageRestartFailed: "Yappers n'a pas pu redémarrer. Redémarre-le toi-même.",
  oldDataTitle: "Anciennes données",
  oldDataDescription:
    "Les dossiers mis de côté par Yappers restent jusqu'à ce que tu les supprimes. Supprimer l'un d'eux détruit d'abord ses clés.",
  oldDataKept: (date: string): string => `Mis de côté ${date}`,
  oldDataDatabase: "base de données",
  oldDataVault: "clés",
  oldDataContains: (parts: readonly string[]): string => `Contient ${parts.join(" et ")}`,
  oldDataContainsNone: "Aucune base de données ni clé à l'intérieur",
  oldDataFound: "Anciennes données trouvées",
  oldDataRecovered: "Récupérées",
  oldDataRecover: "Récupérer",
  oldDataDelete: "Supprimer",
  oldDataDeleteTitle: (name: string): string => `Supprimer ${name} ?`,
  oldDataDeleteDescription:
    "Cela supprime définitivement le dossier des anciennes données. Ses clés sont détruites d'abord, et c'est irréversible.",
  oldDataDeletePrompt: (name: string): string => `Tape ${name} pour le supprimer.`,
  oldDataDeleteConfirm: "Supprimer les anciennes données",
  oldDataDeleteFailed: (code: string): string =>
    commandErrorMessage("fr", code, "settings.oldDataDeleteFailed"),
  oldDataDeleted: "Anciennes données supprimées.",
  oldDataReminder:
    "Tes anciennes données sont toujours gardées de côté. Supprime-les quand tu n'en as plus besoin.",
  oldDataLoadFailed: "Impossible de lire les dossiers des anciennes données.",
  reshare: "Repartage",
  pause: "Pause",
  pauseDetail: "Cesse de servir les copies jusqu'à ta reprise, y compris les transferts en cours.",
  resources: "Ressources",
  cacheCustom: "Taille personnalisée",
  cacheUnit: "Unité de taille",
  cacheSize: "Taille du cache",
  /** `used` is the formatted size the copies take now. */
  cacheSizeDetail: (used: string): string =>
    `Les fichiers de Space des autres que tu as ouverts ; les moins utilisés partent en premier. Les fichiers des conversations sont gardés à part. Utilisation actuelle : ${used}.`,
  cacheSizeNone: "Aucun",
  cacheSizeUnlimited: "Illimitée",
  contentLimit: "Limite de contenu",
  contentLimitDetail: "Combien de copies garder. 0 : n'en garder aucune.",
  concurrentTransfers: "Transferts simultanés",
  concurrentTransfersDetail: "Copies servies à la fois. 0 : ne jamais servir de copies.",
  uploadRate: "Débit d'envoi",
  uploadRateDetail: "Vitesse d'envoi des copies. 0 : ne jamais envoyer de copies.",
  /** The native custody preview supplies the estimated release count and bytes. */
  releaseCopiesTitle: "Laisser partir des copies ?",
  contributionStale: "Ces réglages ont changé. Vérifie les valeurs actualisées et enregistre à nouveau.",
  releaseCopiesEstimate: (count: number, bytes: string) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    const copies = plural === "one" ? `${count} copie` : `${count} copies`;
    const verb = plural === "one" ? "sera retirée" : "seront retirées";
    return `Environ ${copies} (${bytes}) ${verb}. Tes envois et les fichiers de conversation reçus restent ; les retélécharger demandera quelqu'un en ligne.`;
  },
  releaseCopiesConfirm: "Enregistrer et laisser partir",
  releaseCopiesChanged: "Ces réglages ont changé pendant ta décision.",
  conditions: "Conditions",
  network: "Réseau",
  battery: "Batterie",
  content: "Copies",
  /** `used` and `limit` are formatted amounts of one kind (bytes or a count). */
  usageOfLimit: (used: string, limit: string): string => `${used} sur ${limit}`,
  ownUsage: "Tes fichiers",
  /** `size` is a formatted byte size. */
  receivedUsage: "Reçus dans les conversations",
  ownUsageValue: (size: string, count: number): string => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${size} dans ${count} fichier` : `${size} dans ${count} fichiers`;
  },
  networkRequireAllowed: "Uniquement sur un réseau non limité",
  networkAllowUnknown: "Pause sur un réseau limité",
  networkAllowConstrained: "Aussi sur un réseau limité",
  batteryRequireAllowed: "Uniquement sur secteur",
  batteryAllowUnknown: "Pause sur batterie",
  batteryAllowConstrained: "Aussi sur batterie",
  networkSignal: (signal: ContentResourceSettings["networkSignal"]): string => {
    switch (signal) {
      case "allowed":
        return "Maintenant : non limité";
      case "constrained":
        return "Maintenant : limité";
      case "unknown":
        return "Maintenant : inconnu sur cet appareil";
    }
  },
  batterySignal: (signal: ContentResourceSettings["batterySignal"]): string => {
    switch (signal) {
      case "allowed":
        return "Maintenant : sur secteur";
      case "constrained":
        return "Maintenant : sur batterie";
      case "unknown":
        return "Maintenant : inconnu sur cet appareil";
    }
  },
  decision: (decision: ContentResourceSettings["decision"]): string => {
    switch (decision) {
      case "allowed":
        return "Activé : les copies sont servies aux membres qui les demandent";
      case "disabled":
        return "Désactivé : seuls tes propres envois sont servis";
      case "paused":
        return "En pause : seuls tes propres envois sont servis";
      case "bandwidth_limit":
        return "Arrêté : le débit d'envoi est à 0";
      case "network_constrained":
        return "En attente : ce réseau est limité";
      case "battery_constrained":
        return "En attente : cet appareil est sur batterie";
      case "serve_concurrency_limit":
        return "Arrêté : les transferts simultanés sont à 0";
    }
  },
  storageScreenTitle: "Stockage",
  storageScreenDescription: "Ce que cet appareil garde et ce qui peut être retéléchargé plus tard.",
  storageUsageTitle: "Utilisation",
  storageUsageDescription: (total: string): string => `${total} sur cet appareil.`,
  storageCacheDisabled: "Mise en cache automatique désactivée",
  storageNoLimit: "Aucune limite automatique",
  storageOfLimit: (limit: string): string => `sur ${limit} de limite automatique`,
  storageByChat: "Utilisation par conversation",
  storagePartial: "Certaines conversations n'ont pas pu être lues ; ces chiffres sont un minimum.",
  storageKinds: {
    attachments: "Fichiers",
    stickers: "Stickers",
    avatars_covers: "Avatars et couvertures",
    yapp_state: "État des Yapp",
    caches: "Caches",
  },
  storageAllChats: "Toutes les conversations",
  storageAllKinds: "Tous les types",
  storageFilterKind: "Type de fichier",
  storageFilterChat: "Conversation",
  storageSort: "Trier",
  storageSortDate: "Plus récents",
  storageSortSize: "Plus volumineux",
  storageSortName: "Nom",
  storageSelectAll: "Sélectionner tous les fichiers listés",
  storageSelectFile: (name: string): string => `Sélectionner ${name}`,
  storageDelete: "Supprimer les copies locales",
  storageDeleteSelected: (count: number): string => `Supprimer ${count}`,
  storageDeleteTitle: "Supprimer les copies locales ?",
  storageDeleteConfirm: (count: number, size: string): string =>
    `${count} fichiers (${size}) quittent cet appareil. Les conversations gardent leurs messages et les fichiers peuvent être retéléchargés.`,
  storageDeleteLastCopy: (count: number, size: string): string =>
    `${count} fichiers (${size}) comprennent un envoi de votre part ou un fichier de message direct dont l'autre personne peut encore avoir besoin. Ces dernières copies ne peuvent pas être récupérées depuis cet appareil.`,
  storageDeleted: (count: number): string => `${count} fichiers locaux supprimés.`,
  storageDeleteResult: (removed: number, failed: number): string =>
    `${removed} supprimés ; ${failed} conservés.`,
  storageChanged: "La liste du stockage a changé. Vérifiez-la et réessayez.",
  storageEmpty: "Aucun fichier ne correspond à ces filtres.",
  storageOwnUpload: "Votre envoi",
  storageLastCopy: "Dernière copie",
  storageUnshared: "Non partagé",
  storageStopSharing: "Ne plus partager",
  storageResumeSharing: "Partager à nouveau",
  storageFilesTitle: "Fichiers",
  storageFilesDescription: (count: number): string =>
    `${count} fichiers téléchargés que cet appareil peut supprimer ou ne plus partager.`,
  storageYappsTitle: "Yapps",
  storageYappsDescription:
    "Les données Yapp que garde cet appareil. Les supprimer ici ne supprime jamais le message, et les autres membres gardent leurs copies.",
  storageYappsEmpty: "Aucun Yapp ne garde de données sur cet appareil.",
  storageYappWhere: {
    dm: (chat: string): string => `Message privé avec ${chat}`,
    channel: (chat: string): string => chat,
    room: (chat: string): string => `Salon d'app ${chat}`,
  },
  storageYappOpened: (date: string): string => `Ouvert pour la dernière fois le ${date}`,
  storageYappNeverOpened: "Jamais ouvert sur cet appareil",
  storageYappSize: (size: string): string => `Environ ${size}`,
  storageYappParts: (state: string, storage: string, app: string): string =>
    `état partagé ${state}, stockage local ${storage}, app ${app}`,
  storageYappHosted: "Vous l'hébergez",
  storageYappKept: {
    dm: "L’état partagé fait partie de votre historique. Pour supprimer le Yapp et ses données de cet appareil, ouvrez « Infos de l'appli » et choisissez « Retirer de cette conversation ».",
    channel: "Vous hébergez ce Yapp. Pour arrêter de l’héberger et retirer son état partagé, supprimez le message du Yapp dans le salon.",
    room: "La salle a besoin de cet état partagé. Pour que tout le monde reparte de zéro, demandez à la personne qui gère la salle de remplacer l’application.",
  },
  storageYappDelete: "Supprimer les données",
  storageYappDeleteLabel: (name: string): string => `Supprimer les données de ${name}`,
  storageYappDeleteTitle: (name: string): string => `Supprimer les données de ${name} ?`,
  storageYappDeleteConfirm: (size: string): string =>
    `Environ ${size} quittent cet appareil : le stockage local du Yapp et sa copie de l'état partagé. Le message reste dans la conversation et les autres membres gardent leurs copies. Quand vous rouvrez le Yapp, l'état partagé revient depuis eux.`,
  storageYappDeleteKeptConfirm: (size: string, hosted: boolean): string =>
    `Environ ${size} du stockage local de ce Yapp quittent cet appareil. ${hosted ? "Vous hébergez ce Yapp, donc" : "Dans cette conversation,"} son état partagé reste ici. Le message reste et les autres membres gardent leurs copies.`,
  storageYappDeleteAll: "Supprimer toutes les données Yapp",
  storageYappDeleteAllTitle: "Supprimer toutes les données Yapp de cet appareil ?",
  storageYappDeleteAllConfirm: (count: number, size: string): string =>
    `${count === 1 ? "1 Yapp" : `${count} Yapps`}, environ ${size}. Les messages et l’état partagé protégé sont conservés. Les données locales de cet appareil sont définitivement supprimées.`,
  storageYappDeleted: (size: string): string => `Données Yapp supprimées, ${size} libérés.`,
  storageYappDeleteResult: (cleared: number, failed: number): string =>
    `${cleared} supprimés ; ${failed} restés.`,
  storageYappAutoTitle: "Nettoyage automatique",
  storageYappAuto:
    "Les données locales d'un Yapp partent quand son message est supprimé. Après 30 jours sans l'ouvrir ici, seul l'état partagé que cet appareil peut récupérer depuis la conversation est effacé ; le stockage propre du Yapp reste jusqu'à ce que vous le supprimiez. Les Yapps que vous hébergez sont gardés.",
  storageYappAutoPending: "La première vérification a lieu peu après le démarrage de l'app.",
  storageYappAutoNone: (date: string): string => `Rien à nettoyer. Dernière vérification le ${date}.`,
  storageYappAutoFreed: (size: string, count: number, date: string): string =>
    `${size} libérés sur ${count} Yapps depuis le démarrage de l'app. Dernière vérification le ${date}.`,
  storageLimitTitle: "Limite automatique du cache",
  storageLimitDescription:
    "À la limite, les fichiers les plus anciens des autres sont retirés en premier. Vos envois et fichiers de MP restent, et un fichier ouvert est retéléchargé.",
  storageLimit: "Limite du cache",
  storageLimitSaved: "Limite de stockage enregistrée.",
  storagePruneTitle: "Libérer de l'espace",
  storagePruneDescription: "Retirer les copies locales anciennes, les plus anciennes d'abord. Les dernières copies restent.",
  storagePrune: "Retirer les copies anciennes",
  storagePruneAges: {
    2592000000: {
      label: "Plus de 30 jours",
      confirm: "Retirer les copies locales de plus de 30 jours dans la conversation et le type choisis ? Les messages et fichiers des conversations restent.",
    },
    7776000000: {
      label: "Plus de 90 jours",
      confirm: "Retirer les copies locales de plus de 90 jours dans la conversation et le type choisis ? Les messages et fichiers des conversations restent.",
    },
    31536000000: {
      label: "Plus de un an",
      confirm: "Retirer les copies locales de plus de un an dans la conversation et le type choisis ? Les messages et fichiers des conversations restent.",
    },
  },
  storagePruned: (removed: number, size: string, failed: number): string =>
    `${removed} fichiers (${size}) retirés${failed > 0 ? ` ; ${failed} conservés` : ""}.`,
  storagePruneTarget: "Réduire à",
  storagePruneToSize: "Réduire",
  storagePruneTargetDescription: (size: string): string =>
    `Copies que tu peux retirer dans la conversation et le type choisis : ${size}. La réduction retire les plus anciennes d'abord jusqu'à ce que tout tienne.`,
  storagePruneTargetConfirm: (size: string): string =>
    `Retirer les copies locales les plus anciennes dans la conversation et le type choisis jusqu'à ce qu'il reste au plus ${size} ? Les dernières copies, les messages et les fichiers des conversations restent.`,
  error: (code: string): string => commandErrorMessage("fr", code, "settings.error"),
} as const;
