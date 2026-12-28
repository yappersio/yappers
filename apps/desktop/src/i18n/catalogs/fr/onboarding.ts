import { commandErrorMessage } from "../../commandErrors";
import type { PairingFailure } from "../../../bridge/backend";


export const onboardingMessages = {
  refreshPairing: "Actualiser",
  pairingRefreshed: "Nouveau code d'association lancé.",
  pairingOldCodeEnded: "L'ancien code ne fonctionne plus.",
  // The pre-product frame and the stepper (design-system 10.13).
  progressLabel: "Progression de la configuration",
  stepChatMode: "Mode de conversation",
  stepPermissions: "Autorisations",
  stepConnectionPrivacy: "Connexion",
  stepExperience: "Ambiance",
  stepAccount: "Compte",
  stepPassword: "Mot de passe",
  stepBackup: "Sauvegarde",
  stepProfile: "Profil",
  stepReady: "Prêt",
  stepImport: "Importer",
  stepPair: "Associer",
  // Pick your experience (10.13.1).
  experienceTitle: "Choisis ton ambiance",
  experienceSubtitle: "Tu pourras changer d'apparence dans les réglages.",
  continue: "Continuer",
  // Permissions (phone only, decision 2026-10-25): asked once here, before the first call or message.
  permissionsTitle: "Autorise le micro et les notifications",
  permissionsLead: "Les appels et les salons vocaux ont besoin du micro, et les notifications t'avertissent des nouveaux messages. Tu pourras changer les deux plus tard dans les réglages.",
  permissionMicrophone: "Microphone",
  permissionMicrophoneHint: "Pour les appels et les salons vocaux",
  permissionNotifications: "Notifications",
  permissionNotificationsHint: "Pour les messages quand Yappers est fermé",
  permissionFullScreen: "Appels sur l'écran verrouillé",
  permissionFullScreenHint: "Permet d'afficher les appels sur l'écran verrouillé",
  permissionAllow: "Autoriser",
  permissionAllowed: "Autorisé",
  permissionOpenSettings: "Ouvrir les réglages",
  // Entry (10.13.2).
  welcomeTitle: "Bienvenue sur Yappers",
  welcomeLead: "Démarre de zéro, ou apporte ton compte sur cet appareil.",
  backToExperience: "Retour aux ambiances",
  createAccount: "Créer un compte",
  createTitle: "Je découvre Yappers",
  createDescription:
    "Crée un compte et enregistre ses 12 mots de récupération.",
  existingTitle: "J'ai déjà un compte",
  existingDescription: "Apporte ton compte sur cet appareil.",
  importWithSeed: "Utiliser les mots de récupération",
  pairThisDevice: "Associer à un autre appareil",
  preparing: "Préparation",
  entryFailed: "Ça n'a pas marché",
  // Create and backup (10.13.3).
  backupTitle: "Tes mots de récupération",
  backupWarningTitle: "Garde ces mots secrets",
  backupWarningBody:
    "Ils sont ta seule sauvegarde, et quiconque les a possède ton compte.",
  seedWords: "Mots de récupération",
  hideWords: "Masquer les mots",
  hideWordsShort: "Masquer",
  showWordsShort: "Afficher",
  backedUp: "Je les ai notés",
  returnToWords: "Retour aux mots",
  verifyTitle: "Vérifie ta sauvegarde",
  verifyDetail: "Tape les mots à ces positions depuis ta liste.",
  wordPosition: (position: number) => `Mot ${position}`,
  wordCheckPlaceholder: "Tape le mot",
  wordCheckHelp: "Tape chaque mot exactement comme il apparaît sur ta liste.",
  showWord: "Afficher le mot",
  verifying: "Vérification",
  backupOpening: "Ouverture de tes mots de récupération\u2026",
  backupResumeFailed: "Impossible de rouvrir tes mots de récupération",
  // Import (10.13.4).
  importTitle: "Importer avec les mots de récupération",
  importSecurityNote:
    "Restaure ton compte et l'accès admin. Les messages ne sont pas inclus.",
  importSpacesNote:
    "Les Spaces reviennent quand tes autres appareils se synchronisent, ou via le lien d'invitation d'un membre.",
  importSourceTitle: "Où sont tes données ?",
  importSourceLead:
    "Tes mots font revenir le compte ; choisis d'où viennent les messages, les Spaces et les réglages.",
  importSourceDevice: "Un autre appareil est en ligne",
  importSourceDeviceHint: "Synchronise depuis un appareil déjà connecté à ce compte.",
  importSourceFriend: "Un ami de confiance a une sauvegarde",
  importSourceFriendHint: "Demande à l'ami qui garde une copie chiffrée de ton compte.",
  importSourceFile: "J'ai un fichier de sauvegarde",
  importSourceFileHint: "Ouvre le fichier que tu as exporté depuis Yappers.",
  importSourceEmpty: "Démarrer à vide",
  importSourceEmptyHint: "Entre tout de suite dans le compte ; tes appareils et la copie d'un ami se synchroniseront ensuite.",
  seedWordLabel: (position: number) => `Mot ${position}`,
  seedPasteHint: "Colle une phrase complète, ou tape chaque mot.",
  seedLengthLabel: "Nombre de mots",
  seedLengthOption: (count: number) => `${count} mots`,
  seedWordCount: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return `${count} ${plural === "one" ? "mot" : "mots"} sur 12 ou 24`;
  },
  seedWordCountRequirement: "Saisis exactement 12 ou 24 mots de récupération.",
  seedWordStructureRequirement: "Utilise des mots anglais sans chiffres ni ponctuation.",
  showSeedWords: "Afficher les mots",
  clearSeedWords: "Effacer",
  clearSeedConfirmTitle: "Effacer les mots saisis ?",
  clearSeedConfirmBody: "Tous les mots que tu as tapés sur cet écran sont retirés.",
  clearSeedConfirmAction: "Effacer les mots",
  leaveImportConfirmTitle: "Revenir en arrière et effacer les mots ?",
  leaveImportConfirmBody: "Tous les mots que tu as tapés sur cet écran sont retirés quand tu le quittes.",
  leaveImportConfirmAction: "Revenir en arrière",
  importing: "Importation",
  import: "Importer",
  // Profile setup (10.13.6).
  profileSetupTitle: "Configure ton profil",
  profileSetupLead: "Ajoute le nom que les gens voient. Une photo, la section À propos et le statut sont facultatifs.",
  profilePreviewName: "Ton nom affiché",
  displayName: "Nom affiché",
  displayNamePlaceholder: "Ton nom ou un surnom",
  displayNameHelp: "Les personnes que tu ajoutes voient ce nom. Tu pourras le changer plus tard.",
  displayNameRequired: "Ajoute un nom pour continuer.",
  displayNameCount: (count: number, limit: number) => `${count}/${limit}`,
  about: "À propos",
  aboutPlaceholder: "Une ligne sur toi",
  aboutHelp: "Facultatif. Tes amis le voient.",
  profileStatus: "Statut du profil",
  profileStatusPlaceholder: "Disponible, occupé ou le tien",
  profileStatusHelp: "Choisis-en un ou écris le tien, jusqu'à 15 caractères.",
  profileStatusOptions: "Ouvrir les options de statut du profil",
  profileStatusTemplates: ["Disponible", "Occupé", "Concentré", "Absent"],
  profileStatusSuggested: "Suggéré",
  profileStatusCustom: "Personnalisé",
  profileStatusClear: "Effacer le statut",
  profileStatusUseCustom: (value: string) => `Utiliser « ${value} »`,
  profileStatusOptionCount: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} option disponible` : `${count} options disponibles`;
  },
  profileStatusChooseCustom: "Choisis le statut personnalisé dans la liste avant d'enregistrer.",
  profileStatusCount: (count: number, limit: number) => `${count} / ${limit} caractères`,
  profilePrivacy:
    "Ton nom peut être vu par n'importe qui. La section À propos et le statut sont réservés à tes amis.",
  saveProfile: "Enregistrer le profil",
  // Finalization and the handoff (10.13.7).
  finalizationTitle: "Ton Yappers est prêt",
  finalizationDetail: "Vérifié sur cet appareil.",
  finalizationIdentity: "Identité",
  finalizationIdentityReady: "L'identité du compte est prête",
  finalizationDevice: "Cet appareil",
  finalizationDeviceSecured: "Cet appareil est prêt",
  finalizationDeviceAttention: "Cet appareil nécessite ton attention",
  finalizationStorage: "Stockage local",
  finalizationStorageReady: "Le stockage est prêt",
  finalizationStorageDegraded: "Le stockage nécessite ton attention",
  finalizationStorageUnavailable: "Le stockage est indisponible",
  finalizationNetwork: "Réseau",
  finalizationNetworkUnconfigured: "Réseau non configuré",
  finalizationNetworkWaiting: "Le réseau attend le compte",
  finalizationNetworkStarting: "Le réseau démarre",
  finalizationNetworkReady: "Le réseau est prêt",
  finalizationNetworkError: "Le réseau a signalé une erreur",
  finalizationNetworkStopped: "Le réseau est arrêté",
  finalizationNetworkNonBlocking: "Yappers fonctionne hors ligne, tu n'as pas besoin d'attendre.",
  finalizationPreparing: "Ouverture de ton compte\u2026",
  finalizationContinue: "Entrer dans Yappers",
  handoffFrom: "Bienvenue",
  handoffTo: "Accueil",
  // Pairing, the joiner side (10.13.5).
  deviceNameLabel: "Nommer cet appareil",
  pairDeviceHeading: "Associer cet appareil",
  pairDeviceDetail:
    "Sur ton autre appareil, ouvre Appareils et choisis Associer un appareil. Un téléphone scanne ce QR ; un ordinateur tape le code court.",
  scanCodeStep: "Affiche un code sur ton autre appareil (Appareils, Associer un appareil, Afficher un code à la place), puis scanne-le ou tape son code court ici.",
  codeConnectingStep: "Connexion à ton autre appareil avec son code. Garde le code ouvert là-bas.",
  enterOtherCode: "Saisir un code depuis ton autre appareil",
  enterOtherCodeHint: "Son code court (XXXXX-XXXXX) ou son code long.",
  showCodeInstead: "Afficher un code à la place",
  reachingOtherDevice: "Connexion à ton autre appareil…",
  pairingQrCode: "QR d'association d'appareil",
  comparisonTitle: "Vérifie les mots",
  comparisonJoinerStep: "Ton autre appareil affiche quatre mots. Continue seulement s'ils sont identiques.",
  comparisonJoinerAccount: "Adhésion à",
  comparisonNoName: "Aucun nom",
  comparisonMatch: "Identiques",
  comparisonMismatch: "Différents",
  comparisonJoinerConfirmed: "Confirme maintenant sur ton autre appareil.",
  comparisonWhy: "Pourquoi des mots ?",
  comparisonWhyBody:
    "Des mots identiques signifient que tes deux appareils se parlent entre eux, et non à quelqu'un qui a copié ton code. Pas de mots sur l'autre appareil ? Choisis « Ils ne correspondent pas ».",
  pairingCode: "Code d'association",
  copyPairingCode: "Copier",
  pairingCodeCopied: "Copié",
  pairingCodeCopyFailed: "Impossible de copier le code d'association.",
  expiresIn: (countdown: string) => `Expire dans ${countdown}`,
  pairingExpiryAnnouncement: (
    threshold: "one_minute" | "thirty_seconds" | "ten_seconds" | "expired",
  ): string => {
    switch (threshold) {
      case "one_minute":
        return "Le code d'association expire dans moins d'une minute.";
      case "thirty_seconds":
        return "Le code d'association expire dans moins de 30 secondes.";
      case "ten_seconds":
        return "Le code d'association expire dans moins de 10 secondes.";
      case "expired":
        return "Le code d'association a expiré.";
    }
  },
  codeExpired: "Ce code a expiré",
  accountSyncing: "Mise à jour avec ton appareil",
  accountSyncingDetail:
    "Ton profil et tes amis arrivent depuis ton autre appareil.",
  devicePreparing: "Installation",
  devicePreparingDetail: "Configuration sécurisée de cet appareil.",
  pairingCancelling: "Annulation de l'association",
  pairingCancellingDetail: "Nettoyage de cette association.",
  pairingInterrupted: "L'association a été interrompue",
  pairingDiscardDetail: "Abandonne cette association inachevée avant de recommencer.",
  discardPairing: "Abandonner l'association",
  retryPairingDiscard: "Réessayer le nettoyage",
  pauseSync: "Suspendre la synchro",
  resumeSync: "Reprendre la synchro",
  historyUnavailable: "Mets un de tes autres appareils en ligne pour récupérer l'historique du compte.",
  pairingApprovalReceived: "Approbation reçue. Garde ton autre appareil ouvert et reprends la synchronisation ici.",
  pairingApprovalUnconfirmed: "Cet appareil n'a pas encore reçu l'approbation. Reprends si l'autre appareil a approuvé, ou reviens à la configuration et associe à nouveau.",
  pairingReturnTitle: "Revenir à la configuration ?",
  pairingReturnDetail: "Le jumelage inachevé et ses clés seront supprimés de cet appareil. Tes autres appareils garderont leurs données. Si cet appareil figure encore dans leur liste, retire-le avant de le jumeler à nouveau.",
  pairingReturnToSetup: "Revenir à la configuration",
  syncCanResume: "La synchro peut reprendre là où elle s'est arrêtée.",
  resume: "Reprendre",
  retry: "Réessayer",
  diagnosticCode: (code: string) => `Code de diagnostic : ${code}`,
  failureTitle: (reason: PairingFailure): string => {
    switch (reason) {
      case "timed_out":
        return "Délai d'association dépassé";
      case "source_unavailable":
        return "Autre appareil introuvable";
      case "device_limit":
        return "Limite d'appareils atteinte";
      case "words_mismatch":
      case "words_rejected":
      case "words_timed_out":
      case "invitation_ended":
      case "invitation_expired":
      case "invitation_unreachable":
        return "L'association s'est arrêtée";
      case "keystore_unavailable":
        return "Cet appareil ne peut pas garder ses clés";
      case "interrupted":
        return "L'association a été interrompue";
      case "withdrawn":
        return "Autorisation de jumelage retirée";
      case "sync_refused":
        return "La synchro n'a pas abouti";
      case "failed":
        return "L'association n'a pas pu aboutir";
    }
  },
  failureDetail: (reason: PairingFailure): string =>
    reason === "withdrawn"
      ? "Ton autre appareil indique que cet appareil a été retiré ou que son autorisation a été annulée. Reviens à la configuration pour le jumeler à nouveau."
      : reason === "sync_refused"
        ? "Une partie de ton compte ne s'est pas synchronisée. Garde les deux appareils ouverts sur la dernière version de Yappers, puis reprends."
        : commandErrorMessage("fr", "pairing_" + reason, "onboarding.failureDetail"),
  error: (code: string): string => commandErrorMessage("fr", code, "onboarding.error"),
} as const;
