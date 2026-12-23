import { commandErrorMessage } from "../../commandErrors";
import type { ActivityItemSnapshot, AppSnapshot } from "../../../bridge/backend";

export const homeMessages = {
  title: "Accueil",
  contextTitle: "Réseau",
  spacesSectionTitle: "Spaces",
  peopleSectionTitle: "Personnes",
  showAllSpaces: "Tous les Spaces",
  showAllPeople: "Toutes les personnes",
  noSpacesYet: "Aucun Space pour l'instant.",
  noPeopleYet: "Aucune personne pour l'instant.",
  spaceUnreadCount: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} non lu` : `${count} non lus`;
  },
  setUpProfileTitle: "Configure ton profil",
  /** The greeting before the display name ("Good evening, Deniz"); the name follows it. */
  greetingLead: (period: "morning" | "afternoon" | "evening" | "night"): string => {
    switch (period) {
      case "morning":
        return "Bonjour,";
      case "afternoon":
        return "Bonjour,";
      case "evening":
        return "Bonsoir,";
      case "night":
        return "Bonne nuit,";
    }
  },
  devicesTitle: "Tes appareils",
  allDevices: "Tous les appareils",
  voicePeople: "Dans le salon",
  voicePeopleMore: (count: number) => `+${count}`,
  voiceGoToRoom: "Aller au salon",
  /** The unread Spaces under the attention items (decision 2026-09-29). */
  unreadSpacesTitle: "Non lus dans les Spaces",
  unreadSpacesAll: "Tout voir",
  unreadSpacesMoreChannels: (count: number) => `+${count}`,
  unreadMentionsLabel: (count: string) => `Mentions non lues : ${count}`,
  unreadMentionsPartial: "Certaines mentions peuvent manquer",
  unreadSpaceLabel: (space: string, count: string, channel: string) => {
    const plural = new Intl.PluralRules("fr-FR").select(Number(count.replace(/\s/g, "")));
    return `${space} : ${count} ${plural === "one" ? "non lu" : "non lus"}. Ouvrir #${channel}`;
  },
  moreDevices: (count: number) => `+${count} de plus`,
  recentActivityTitle: "Activité récente",
  recentActivityLoading: "Chargement de l'activité récente…",
  recentActivityEmpty: "Aucune activité récente.",
  recentActivityFailed: (_code: string) => commandErrorMessage("fr", _code, "home.recentActivityFailed"),
  activityState: (state: ActivityItemSnapshot["state"]): string => {
    switch (state) {
      case "sent":
        return "Envoyé";
      case "pending":
        return "En cours";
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
  networkState: (
    state: AppSnapshot["backend"]["network"]["state"],
  ): string => {
    switch (state) {
      case "ready":
        return "Le réseau fonctionne";
      case "starting":
        return "Le réseau démarre";
      case "waiting_for_account":
        return "En attente d'un compte";
      case "unconfigured":
        return "Réseau non configuré";
      case "error":
        return "Erreur réseau";
      case "stopped":
        return "Réseau arrêté";
    }
  },
  attention: "Nécessite ton attention",
  recentTitle: "Récent",
  recentNew: "Nouveau",
  recentShowInChat: "Afficher dans la conversation",
  requestsTitle: "Demandes d'ami",
  requestsAll: (count: number) => `Tout (${count})`,
  settingsAction: "Réglages",
  viewActivityAction: "Voir l'activité",
  retryAction: "Réessayer",
  contentStorageDegraded: "Le stockage nécessite ton attention.",
  contentStorageDegradedDetail: "Libère de l'espace ou change les limites dans les réglages.",
  refreshFailed: (_code: string) =>
    commandErrorMessage("fr", _code, "home.refreshFailed"),
  refreshFailedDetail: "Certaines informations ici peuvent être périmées tant que ça échoue.",
} as const;
