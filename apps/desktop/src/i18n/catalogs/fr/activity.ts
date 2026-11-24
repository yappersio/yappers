import { commandErrorMessage } from "../../commandErrors";
import type {
  ActivityItemSnapshot,
  ActivityDeliveryIssue,
  ActivityDeliveryReason,
  AppSnapshot,
  ContentProviderActivitySnapshot,
  DeliveryActionResponse,
  DeliveryRetryOutcome,
} from "../../../bridge/backend";

export const activityMessages = {
  title: "Activité réseau",
  recentPackets: (count: number) => {
    if (count === 0) return "Aucun élément";
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? "Dernier élément" : `Derniers ${count} éléments`;
  },
  showAll: "Tout afficher",
  allActivity: "Toute l'activité réseau",
  filters: "Filtres",
  directionFilter: "Sens",
  kindFilter: "Type",
  stateFilter: "État",
  filterAll: "Tout",
  filterIncoming: "Entrant",
  filterOutgoing: "Sortant",
  filterDelivery: "Livraison",
  filterFriendControl: "Gestion des amis",
  needsAttention: "Nécessite ton attention",
  clearFilters: "Effacer",
  noFilterMatches: "Aucun élément ne correspond à ces filtres.",
  pageNumber: (page: number) => `Page ${page}`,
  closeActivity: "Fermer l'activité",
  help: "À propos de l'activité réseau",
  previous: "Précédent",
  next: "Suivant",
  empty: "Aucune activité pour l'instant.",
  detailsTitle: "Détail du paquet",
  technicalDetails: "Détails techniques",
  openDetails: (peerName: string) => `Ouvrir les détails de ${peerName}`,
  retry: "Réessayer",
  waiting: "En attente",
  waitingGroup: (count: number, peerName: string, morePages: boolean) => {
    const prefix = morePages ? "Au moins " : "";
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one"
      ? `${prefix}${count} message pour ${peerName} est en attente`
      : `${prefix}${count} messages pour ${peerName} sont en attente`;
  },
  waitingGroupScope: "Ouvre le groupe pour voir chaque livraison.",
  deliveryExplanation: "État de la livraison",
  deliveryReason: (reason: ActivityDeliveryReason): string => {
    switch (reason) {
      case "queued": return "En attente d'envoi ; pas encore essayé.";
      case "confirmation_pending": return "En attente de confirmation de son appareil.";
      case "confirmation_unverified": return "La réponse n'a pas confirmé la livraison.";
      case "peer_unreachable": return "Impossible d'atteindre son appareil.";
      case "peer_needs_update": return "Ton ami doit mettre à jour Yappers pour cela.";
      case "local_failure": return "Cette tentative n'a pas pu terminer la livraison.";
      case "delivery_stopped": return "Les nouvelles tentatives automatiques sont arrêtées. Ouvre la conversation pour renvoyer.";
      case "local_receipt_missing": return "Livraison enregistrée, mais aucun détail de reçu ici.";
      case "local_delivery_missing": return "Cet appareil n'a pas de détails de livraison locaux pour cet enregistrement.";
      case "cancelled": return "Les nouvelles tentatives ont été annulées sur cet appareil.";
      case "expired": return "La période de nouvelle tentative de la livraison est terminée.";
      case "none": return "Aucune raison de livraison n'est enregistrée pour cet élément.";
    }
  },
  deliveryRecovery: (recovery: ActivityDeliveryIssue["recovery"]): string => {
    switch (recovery) {
      case "wait": return "Tu peux attendre ; les tentatives continuent.";
      case "retry": return "Tu peux réessayer depuis cet appareil.";
      case "open_conversation": return "Ouvre la conversation pour voir les messages disponibles ici.";
      case "check_other_device": return "Vérifie cette conversation sur ton autre appareil.";
      case "none": return "Aucune action de livraison n'est disponible ici.";
    }
  },
  deliverySource: (source: ActivityDeliveryIssue["source"]): string => source === "local_state"
    ? "D'après les enregistrements locaux de cet appareil." : source === "current_attempt"
      ? "Signalé par cette tentative manuelle." : "Cet appareil n'a pas de raison vérifiée à détailler.",
  openConversation: "Ouvrir la conversation",
  actionPending: "Action de livraison en cours…",
  lastManualAction: "Dernière action manuelle",
  noManualAction: "Aucune action de livraison manuelle enregistrée dans cette session.",
  targetChanged: "Cette livraison a changé. Ouvre ses derniers détails.",
  failureStage: "Étape de l'échec",
  /** A retry's failure stage in words; a stage this build does not know is named as it came. */
  failureStageLabel: (stage: string): string => {
    switch (stage) {
      case "route_authority": return "Vérification de la route de l'appareil de ton ami";
      case "connect": return "Connexion";
      case "stream": return "Ouverture du flux";
      case "frame": return "Envoi des données";
      case "resource": return "Ressources locales";
      case "timeout": return "Délai dépassé";
      case "receipt_settlement": return "Confirmation du reçu";
      default: return `Étape inconnue (${stage})`;
    }
  },
  failureCode: "Code de diagnostic de la tentative",
  retryOutcome: (outcome: DeliveryRetryOutcome["outcome"] | null): string => {
    switch (outcome) {
      case "delivered": return "Tentative : l'appareil de ton ami a confirmé la livraison.";
      case "still_waiting": return "Tentative : toujours en attente de confirmation.";
      case "mailbox_queued": return "Tentative : une copie a été mise en file dans la boîte aux lettres ; la livraison n'est pas encore confirmée.";
      case "not_attempted": return "Aucune tentative de livraison n'a été lancée pour cette demande.";
      case "unavailable": return "Le résultat exact de cette demande est indisponible.";
      case null: return "Aucun résultat vérifié pour cette livraison.";
    }
  },
  cancelDelivery: "Annuler la livraison",
  confirmCancel: "Annuler cette livraison ?",
  confirmCancelDescription: (peerName: string) => `Arrête les nouvelles tentatives vers ${peerName}. Une copie déjà reçue ne peut pas être rappelée.`,
  keep: "Garder",
  retryPending: "Demande de nouvelle tentative en attente.",
  cancelResult: (state: DeliveryActionResponse["state"]) =>
    state === "cancelled" ? "Envoi annulé." : "Annulation non confirmée.",
  actionError: (code: string) => commandErrorMessage("fr", code, "activity.actionError"),
  networkState: (
    state: AppSnapshot["backend"]["network"]["state"],
  ): string => {
    switch (state) {
      case "unconfigured":
        return "Réseau non configuré";
      case "waiting_for_account":
        return "En attente d'un compte";
      case "starting":
        return "Démarrage du réseau";
      case "ready":
        return "Le réseau fonctionne";
      case "error":
        return "Le réseau nécessite ton attention";
      case "stopped":
        return "Réseau arrêté";
    }
  },
  packetId: "ID du paquet",
  deliveryId: "ID de livraison",
  contentType: "Type de contenu",
  size: "Taille",
  localRecordDevice: "Appareil de l'enregistrement local",
  attempt: "Tentative",
  lastAttempt: "Dernière tentative",
  nextAttempt: "Prochaine tentative",
  terminalTime: "Heure de fin",
  outgoingContent: "Contenu sortant",
  direction: (direction: ActivityItemSnapshot["direction"]) =>
    direction === "incoming" ? "Entrant" : "Sortant",
  /** In human words, never the raw packet kind (`contentType` sits in the details panel instead). */
  packetKind: (kind: ActivityItemSnapshot["packetKind"]): string => {
    switch (kind) {
      case "generic":
        return "Message privé";
      case "friend_decision":
        return "Décision d'amitié";
    }
  },
  state: (state: ActivityItemSnapshot["state"] | "waiting" | "cancelled"): string => {
    switch (state) {
      case "sent":
        return "Envoyé";
      case "pending":
        return "En cours";
      case "waiting":
        return "En attente";
      case "cancelled":
        return "Annulé";
      case "retrying":
        return "Nouvelle tentative";
      case "received":
        return "Reçu";
      case "failed":
        return "Échec";
      case "expired":
        return "Expiré";
      case "unavailable":
        return "Indisponible";
      case "ignored":
        return "Ignoré";
      case "blocked":
        return "Bloqué";
    }
  },
  providerOutcome: (outcome: ContentProviderActivitySnapshot["outcome"]): string => {
    switch (outcome) {
      case "accepted":
        return "Envoyé";
      case "connected":
        return "Connecté";
      case "rejected":
        return "Refusé";
      case "rate_limited":
        return "Débit limité";
      case "timed_out":
        return "Délai dépassé";
      case "retry_scheduled":
        return "Nouvelle tentative prévue";
      case "transport_error":
        return "Erreur de connexion";
      case "malformed":
      case "invalid_signature":
        return "Demande invalide";
    }
  },
  error: (code: string): string => commandErrorMessage("fr", code, "activity.error"),
} as const;
