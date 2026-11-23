import { commandErrorMessage } from "../../commandErrors";
// Catalog for Settings > About's diagnostics (X1): the build, the network and the
// sync state as Hub can read them, and Copy diagnostics. The copied report
// itself is English in every interface language (features/settings/
// diagnosticsModel.ts): it is for whoever reads a bug report.

import type { RelayConnection } from "../../../features/settings/diagnosticsModel";

export const diagnosticsMessages = {
  title: "Diagnostics",
  description:
    "Pour les rapports de bug. Aucune clé ni texte de message n'est inclus.",
  loading: "Lecture des diagnostics…",
  refresh: "Actualiser les diagnostics",
  reportLabel: "Rapport",
  reportHint: "Tout ce qui suit en texte brut, à coller dans un rapport de bug.",
  copy: "Copier les diagnostics",
  copied: "Diagnostics copiés",
  copyFailed: "Impossible de copier les diagnostics.",
  logsLabel: "Journaux",
  logsHint:
    "Les journaux récents dans un fichier que tu choisis. Secrets et messages sont exclus.",
  saveLogs: "Enregistrer les journaux",
  /** Phones: the same logs go out through the system share sheet (#58). */
  shareLogs: "Partager les journaux",
  shareLogsHint:
    "Les journaux récents via le menu de partage. Secrets et messages sont exclus.",
  logsSaved: (destination: string) => `Journaux enregistrés dans ${destination}`,
  saveLogsFailed: (code: string): string => commandErrorMessage("fr", code, "diagnostics.saveLogsFailed"),
  unavailableLabel: "Impossible à lire",
  buildTitle: "Cette version",
  version: "Version",
  build: "Build",
  buildValue: (commit: string, profile: string, dirty: boolean) =>
    `${commit} · ${profile}${dirty ? " · modifications locales" : ""}`,
  frontend: "Frontend",
  networkTitle: "Réseau",
  relays: "Relais",
  relaysDefault: "Relais par défaut",
  relaysCustom: "Tes propres relais",
  homeRelay: "Relais d'accueil",
  homeRelayNone: "Non signalé",
  relayConnection: "Connexion au relais",
  connection: (state: RelayConnection): string => {
    switch (state) {
      case "connected":
        return "Connecté";
      case "connecting":
        return "Connexion";
      case "fell_back":
        return "Ton relais ne répond pas ; utilisation de ceux par défaut";
      case "off":
        return "Désactivé tant que le réseau ne tourne pas";
      case "not_reported":
        return "Non signalé";
    }
  },
  livePaths: "Chemins actifs",
  paths: (direct: number, relayed: number, unknown: number) =>
    `${direct} direct, ${relayed} via relais${unknown > 0 ? `, ${unknown} inconnus` : ""}`,
  pathsNote: (spaces: number, unread: number) => {
    const plural = new Intl.PluralRules("fr-FR");
    const spacesText = plural.select(spaces) === "one" ? `${spaces} Space` : `${spaces} Spaces`;
    const unreadText = unread > 0
      ? ` ; ${unread} ${plural.select(unread) === "one" ? "illisible" : "illisibles"}`
      : "";
    return `Compté par Space et par personne, sur ${spacesText}${unreadText}.`;
  },
  unresolvedRoutes: "Routes sans adresse",
  networkProblem: "Problème réseau",
  attachmentTransfersTitle: "Transferts de fichiers",
  attachmentTransferBytes: "Octets",
  attachmentTransferTime: "Durée",
  attachmentTransferRanges: "Plages",
  attachmentTransferHolders: "Détenteurs",
  attachmentTransferTransport: "Transport",
  attachmentTransferRetries: "Nouvelles tentatives",
  attachmentTransferStalls: "Blocages",
  attachmentTransferRtt: "RTT minimal",
  attachmentTransferMs: (value: string) => `${value} ms`,
  attachmentTransferNone: "—",
  attachmentTransport: {
    direct: "Direct",
    relay: "Relais",
    mixed: "Mixte",
    unknown: "Inconnu",
  },
  syncTitle: "Synchronisation",
  syncNever: "Pas encore lancée",
  syncLast: "Dernière synchro du compte",
  syncTrigger: (trigger: string): string => {
    switch (trigger) {
      case "startup":
        return "Au démarrage";
      case "account_mutation":
        return "Après une modification du compte";
      case "interval":
        return "Selon la planification";
      case "route_upsert":
        return "Après un changement de route";
      case "recovery_coalesced":
        return "Après une récupération";
      case "sibling_ahead":
        return "Quand un autre appareil avait des nouveautés";
      default:
        return "Autre changement";
    }
  },
  syncRoutes: "Appareils joints",
  syncRoutesValue: (considered: number, succeeded: number, deferred: number, failed: number) => {
    const plural = new Intl.PluralRules("fr-FR");
    const succeededText = plural.select(succeeded) === "one" ? "réussi" : "réussis";
    const deferredText = plural.select(deferred) === "one" ? "reporté" : "reportés";
    return `${succeeded} sur ${considered} ${succeededText}, ${deferred} ${deferredText}, ${failed} en échec`;
  },
  syncDocuments: "Documents traités",
  syncFailures: "Échecs",
  syncFailuresNone: "Aucun",
  syncLastFailure: "Dernier échec de synchro d'appareil",
  syncSkippedContacts: "Contacts ignorés",
  syncLastGovernanceFailure: "Dernier échec de synchro des réglages de Space",
  // The app's health (R-STORE-8): the diagnostics group and the shell's notice.
  healthTitle: "Santé",
  healthData: "Données locales",
  healthDataValue: (damaged: number, repaired: number, checking: boolean): string => {
    const running = checking ? " ; vérifications en cours" : "";
    if (damaged === 0 && repaired === 0) return `Aucun problème détecté${running}`;
    const plural = new Intl.PluralRules("fr-FR");
    const damagedText = plural.select(damaged) === "one" ? `${damaged} endommagé` : `${damaged} endommagés`;
    const repairedText = plural.select(repaired) === "one" ? `${repaired} réparé` : `${repaired} réparés`;
    return `${damagedText}, ${repairedText}${running}`;
  },
  healthStorage: "Stockage",
  healthStorageFull: "Plein",
  healthStorageOk: "Dans sa limite",
  healthStopped: "Services arrêtés",
  healthStoppedNone: "Aucun",
  unavailableValue: "Essaie d'actualiser",
  networkFailed: "Échec de la connexion",
  syncFailed: "Échec de la synchro",
  serviceUnknown: "Service en arrière-plan",
  services: {
    content_provider_lifecycle: "Disponibilité des fichiers",
    protocol_server: "Connexions",
    mailbox_poll: "Vérification des messages",
    account_restore_service: "Récupération du compte",
    account_recovery_discovery: "Recherche de récupération",
    scoped_room_sessions: "Connexions aux Spaces",
    profile_publication: "Mises à jour du profil",
    profile_photos: "Photos de profil",
    backup_buddies: "Amis de sauvegarde",
    dm_history: "Historique des messages",
    cached_mirrors: "Spaces enregistrés",
    attachment_retries: "Téléchargements de fichiers",
    account_sync: "Synchro des appareils",
    route_publication: "Découverte des appareils",
    manifest_refresh: "Mises à jour du compte",
    delivery_retry: "Livraison des messages",
    relationship_publication: "Mises à jour des amis",
    friend_resync: "Synchro des amis",
    relay_fallback: "Récupération de connexion",
  },
  healthNoticeDamagedTitle: "Des données locales sont endommagées",
  healthNoticeDamaged:
    "Certaines parties de Yappers peuvent ne pas fonctionner. Une restauration depuis tes mots de récupération les répare.",
  healthNoticeFullTitle: "Le stockage est plein",
  healthNoticeFull: "Libère de l'espace pour que les nouveaux fichiers puissent être gardés.",
  healthNoticeStoppedTitle: "Un service en arrière-plan s'est arrêté",
  healthNoticeStopped: "Les messages peuvent arriver en retard jusqu'au redémarrage de Yappers.",
} as const;
