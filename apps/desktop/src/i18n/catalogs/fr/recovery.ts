import { commandErrorMessage } from "../../commandErrors";
// Startup and account recovery (design-system 10.14).
export const recoveryMessages = {
  showWords: "Afficher les mots de récupération",
  showWordsWarning: "Quiconque voit ces mots peut prendre ton compte. Vérifie que personne ne regarde et ne fais pas de capture d'écran.",
  showWordsDone: "Terminé",
  showWordsWrongPassword: "Mot de passe erroné. Réessaie.",
  showWordsWait: "Attends un instant avant de retenter ton mot de passe.",
  showWordsUnavailable: "Les mots de récupération vivent sur tes appareils admin.",
  showWordsFailed: "Impossible d'afficher les mots de récupération. Réessaie.",
  startupSchemaTitle: "Version des données non prise en charge",
  startupStoreTitle: "Impossible de lire les données locales",
  startupBackendTitle: "Yappers ne répond pas",
  // A start whose local data did not open (R-DESK-3): a title and a line per failure code.
  startupIoTitle: "Impossible d'atteindre le dossier de données",
  startupIoDetail:
    "Vérifie qu'aucun programme, comme un antivirus, ne bloque le dossier.",
  startupBusyTitle: "Un autre programme utilise tes données",
  startupBusyDetail:
    "Ferme le programme qui a ouvert le dossier de données de Yappers, puis réessaie. Rien n'a été modifié.",
  startupDiskFullTitle: "Le disque est plein",
  startupDiskFullDetail: "Libère de l'espace, puis réessaie. Rien n'a été modifié.",
  startupCorruptTitle: "Tes données locales sont endommagées",
  startupCorruptDetail: "Réessaie. Si ça continue d'échouer, récupère tes données.",
  startupPairingTitle: "L'association n'a pas pu reprendre",
  startupPairingDetail:
    "Une association d'appareil inachevée n'a pas pu être lue. Réessaie, ou enregistre les journaux.",
  startupOpenTitle: "Impossible d'ouvrir tes données",
  startupOpenDetail: "Réessaie. Si ça continue d'échouer, récupère tes données.",
  startupKeystoreTitle: "Déverrouille ton trousseau",
  startupKeystoreDetail:
    "Yappers ne peut pas lire la clé de ton appareil parce que le trousseau système a refusé ou n'est pas disponible. Déverrouille-le (ou termine la configuration du keystore Android), puis réessaie.",
  startupKeystorePersistentTitle: "Ton trousseau refuse toujours",
  startupKeystorePersistentDetail:
    "Le trousseau a refusé plusieurs fois, Yappers ne peut donc pas lire la clé de ton appareil. Déverrouille-le et réessaie. Un nouveau départ garde tes anciennes données de côté.",
  startupNewerAppTitle: "Mets d'abord Yappers à jour",
  startupNewerAppDetail: "Une version plus récente de Yappers a écrit ces données. Mets l'appli à jour pour les ouvrir.",
  startupWipeTitle: "Termine d'abord le nettoyage",
  startupWipeDetail: "Rien ne s'ouvre avant la fin de l'effacement inachevé. Réessaie pour continuer.",
  startupFreshUnavailableTitle: "Le nouveau départ n'est pas disponible",
  startupFreshUnavailableDetail:
    "Cet échec ne peut pas être mis de côté depuis cet écran. Réessaie, ou mets Yappers à jour.",
  startupFreshFailedTitle: "Tes données n'ont pas été déplacées",
  startupFreshFailedDetail:
    "Le dossier de données n'a pas pu être mis de côté, rien n'a donc changé. Ferme les autres applis qui l'utilisent et réessaie.",
  recoverData: "Récupérer les données",
  recoverDataDetail:
    "Nous mettrons les données endommagées de côté, repartirons proprement et ramènerons ce qui peut être lu. Rien n'est supprimé.",
  recoverNewerConfirmTitle: "Récupérer les données d'une version plus récente ?",
  recoverNewerConfirmDetail:
    "Ces données ont été écrites par une version plus récente de Yappers. La récupération les met de côté ; rien n'est supprimé. Cette version ne ramène que ce qu'elle peut lire. La meilleure option est de mettre l'appli à jour.",
  recoverNewerConfirm: "Mettre de côté et récupérer",
  recoverDataFailed: (code: string): string =>
    commandErrorMessage("fr", code, "recovery.recoverDataFailed"),
  exportData: "Exporter mes données",
  exportDataHint: "Ton disque est peut-être en train de lâcher. Copie d'abord tes données sur un autre disque ou une clé USB, puis réessaie.",
  exportDataDone: (destination: string) => `Copié dans ${destination}.`,
  exportDataPartial: (destination: string, failed: number) => `Copié dans ${destination}. ${failed} fichiers n\u2019ont pas pu être lus et ont été laissés de côté.`,
  exportDataFailed: (code: string): string =>
    commandErrorMessage("fr", code, "recovery.exportDataFailed"),
  freshStart: "Démarrer à neuf",
  freshStartTitle: "Mettre tes données de côté ?",
  freshStartDetail:
    "Tes anciennes données sont gardées de côté et Yappers redémarre vide.",
  freshStartConfirm: "Déplacer et redémarrer",
  freshStartWarningContinue: "Continuer",
  freshStartNewerWarningTitle: "Démarrer à neuf quand même ?",
  freshStartNewerWarningDetail:
    "Mets d'abord Yappers à jour si tu peux. Un nouveau départ met ces données de côté ; rien n'est supprimé.",
  freshStartKeystoreWarningTitle: "Démarrer à neuf sans ton trousseau ?",
  freshStartKeystoreWarningDetail:
    "Le trousseau a refusé plusieurs fois. Un nouveau départ garde tes anciennes données de côté.",
  freshStartWord: "démarrer à neuf",
  freshStartTypePrompt: (word: string) => `Tape ${word} pour continuer.`,
  freshStartFailed: (code: string): string => commandErrorMessage("fr", code, "recovery.freshStartFailed"),
  accountRequired: "Cet appareil a besoin d'une récupération",
  accountDetail: "Ton compte ne peut pas être utilisé sur cet appareil pour l'instant.",
  normalActionsBlocked:
    "Les messages, les Spaces et les appareils sont indisponibles jusque-là.",
  refresh: "Actualiser",
  refreshFailed: "L'état du compte n'a pas pu être actualisé.",
  restoreAddBackup: "Ajouter un fichier de sauvegarde",
  restoreBackupAdded: "Sauvegarde ajoutée. Elle revient avec ton compte ; rien d'autre à faire.",
  restoreBackupFailed: (code: string) => commandErrorMessage("fr", code, "recovery.restoreBackupFailed"),
  restoreBackupNewestDefault: "La sauvegarde la plus récente est utilisée. Les fichiers plus anciens demandent ton accord.",
  restoreBackupNewestKept: "La sauvegarde vérifiée la plus récente a été gardée pour cette restauration.",
  restoreBackupOlderTitle: "Utiliser ce fichier de sauvegarde plus ancien ?",
  restoreBackupOlderDetail: "Une sauvegarde plus récente existe. Celle-ci peut manquer de changements récents.",
  restoreBackupUseOlder: "Utiliser le fichier ancien",
  restoreBackupKeepNewest: "Garder la sauvegarde la plus récente",
  restoreBackupDateUnknown: "date indisponible",
  restoreBackupFileDetail: (name: string, date: string) => `${name} (fichier modifié ${date})`,
  restoreBackupWarning: "Ce n'est pas une garantie. Pour être sûr, exporte une copie ou associe un autre appareil.",
  restoreTitle: "Restauration de ton compte",
  restorePhasePending: "Recherche de tes appareils",
  restorePhaseFetching: "Récupération de tes messages et de tes Spaces",
  restorePhaseAuthorizing: "Autorisation de cet appareil",
  restorePhaseActivating: "Finalisation de ton compte",
  restoreStartingEmpty: "Démarrage de ton compte à vide",
  restoreWaitingForFriend: "En attente de ton compte, puis demande à ton ami",
  restoreIncomplete: "Restauration incomplète",
  restoreRetrying: "Nouvelle tentative automatique.",
  restorePaused: "La restauration est en pause.",
  // Dropping a restore that installed nothing: wrong words, or history nobody answered.
  startOver: "Recommencer",
  startOverHint: "Si les mots de récupération sont peut-être faux, recommence et saisis-les à nouveau.",
  startOverTitle: "Recommencer la restauration ?",
  startOverDetail:
    "Cet appareil oublie les mots de récupération que tu as saisis. Rien ne change sur ton compte.",
  startOverFailed: (code: string): string => commandErrorMessage("fr", code, "recovery.startOverFailed"),
  mailboxRecoveryRetrying: "Des données sont encore en route. Nouvelle tentative.",
  mailboxRecoveryIncomplete: "Des données sont encore en route",
  restoreReason: (reason: string | null): string => commandErrorMessage("fr", reason === null ? "account_restore_pending" : "account_restore_" + reason, "recovery.restoreReason"),
  // The recovery words' Copy and Save (test round 1, J).
  wordsCopy: "Copier",
  wordsCopyLabel: "Copier les mots de récupération",
  wordsCopied: "Copié",
  wordsSave: "Enregistrer",
  wordsSaveLabel: "Enregistrer les mots de récupération dans un fichier",
  wordsCopiedNote:
    "Copiés. Effacés du presse-papiers dans 60 secondes ; l'historique du presse-papiers peut les garder.",
  wordsCopyFailed: "Impossible de copier les mots. Sélectionne-les et copie-les toi-même.",
  wordsSaved: (destination: string) => `Enregistré dans ${destination}. Garde le fichier hors ligne.`,
  wordsSaveFailed: (code: string): string => commandErrorMessage("fr", code, "recovery.wordsSaveFailed"),
  wordsFileHeader:
    "Mots de récupération Yappers. Garde ce fichier en sécurité et ne le partage jamais : quiconque a ces mots peut prendre le contrôle de ton compte.",
} as const;
