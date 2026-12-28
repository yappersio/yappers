// Catalog of the notifications (plan slice T5): the Settings section, the Space's notification
// level (its menu in the switcher, P-PRESENCE-SCALE section 4), the channel header's bell and the wording of the system
// notifications themselves. The sounds have no words.

import type { MuteDuration } from "../../../app/notifications/muteUntil";
import type { NotificationLevel } from "../../../app/notifications/notificationLevels";

export const notificationsMessages = {
  section: "Notifications",
  title: "Notifications",
  pushLabel: "Notifications de réveil",
  pushHint: "Reçoit les nouveaux messages pendant que Yappers est fermé. Aucun contenu de message n'est envoyé.",
  pushPrivacy: "Désactivées par défaut en mode privé.",
  pushUnsupported: "Les notifications de réveil sont indisponibles.",
  pushEnabled: "Notifications de réveil activées.",
  pushDisabled: "Notifications de réveil désactivées.",
  pushFailed: "Impossible de mettre à jour les notifications de réveil. Réessaie.",
  pushPending: "Mise à jour des notifications de réveil…",

  mobileSystemTitle: "Notifications système",
  mobileEnable: "Afficher les notifications système",
  mobileChannelName: "Messages et demandes d'ami",
  mobileHiddenBody: "Tu as de l'activité dans Yappers.",
  mobileSilentChannelName: "Messages et demandes d'ami silencieux",
  mobileCallChannelName: "Appels entrants",
  mobileTransferChannel: "Transferts de fichiers",
  mobileTransferTitle: "Transferts de fichiers",
  mobileTransferBody: (count: string): string => {
    const value = Number(count.replace(/\s/g, ""));
    const plural = new Intl.PluralRules("fr-FR").select(value);
    return plural === "one" ? `${count} transfert en cours` : `${count} transferts en cours`;
  },
  backgroundConnection: "Rester connecté en arrière-plan",
  backgroundConnectionDescription: "Livraison plus rapide quand Yappers est en arrière-plan. Garde une notification affichée et consomme plus de batterie.",
  batteryOptimized: "Android peut arrêter Yappers en arrière-plan pour économiser la batterie.",
  batteryOptimizedAction: "Autoriser",
  mobilePermissionLoading: "Vérification de l'autorisation des notifications système…",
  mobilePermissionAllowed: "Les notifications système sont autorisées.",
  mobilePermissionBlocked: "Les notifications système sont bloquées. Autorise-les ici ou dans les réglages Android.",
  mobileChannelBlocked: "Un ou plusieurs canaux de notification sont bloqués dans les réglages Android.",
  mobilePermissionFailed: "Impossible de lire les réglages des notifications système. Essaie dans les réglages Android.",
  mobilePermissionRequest: "Autoriser les notifications",
  mobileOpenSystemSettings: "Ouvrir les réglages Android",
  mobileFullScreenCalls: "Permet d'afficher les appels sur l'écran verrouillé",
  mobileFullScreenAction: "Ouvrir les réglages",


  iosOpenSystemSettings: "Ouvrir les réglages iOS",
  iosPermissionBlocked: "Les notifications système sont bloquées. Autorise-les ici ou dans les réglages iOS.",
  iosPermissionFailed: "Impossible de lire les réglages de notifications. Essaie dans les réglages iOS.",
  iosSoundLimited: "Les sons de notification sont désactivés dans les réglages iOS.",
  iosDeliveryScope: "Dépend d'iOS et des notifications de réveil.",
  iosSoundScope: "Les sons de notification suivent les réglages iOS.",
  mobileSystemUnavailable: "Les notifications système ne sont pas encore disponibles. Les sons ci-dessous jouent quand Yappers est ouvert.",
  mobileDoNotDisturbDescription: "Coupe les notifications ici. Les sons d'interface et le retour tactile restent actifs.",
  haptics: "Retour tactile",

  description:
    "Notifications, sons et Ne pas déranger sur cet appareil.",
  desktop: "Afficher les notifications de bureau",

  showContent: "Afficher le contenu des messages",
  showContentDescription:
    "Désactivé : les notifications disent seulement qu'il y a un nouveau message.",
  soundsGroup: "Sons",
  sounds: "Jouer les sons de notification",

  volume: "Volume",
  volumePercent: (percent: number): string => `${percent}%`,
  testSound: "Jouer un son de test",
  uiSoundsGroup: "Sons d'interface",
  uiSounds: "Jouer les sons d'interface",

  uiVolume: "Volume de l'interface",
  clickSounds: "Jouer un son au clic sur les boutons",

  doNotDisturb: "Ne pas déranger",
  doNotDisturbDescription:
    "Coupe toutes les notifications ici. Les sons d'interface et les compteurs de non-lus restent.",

  spaceNotifications: "Notifications",
  notificationLevel: (level: NotificationLevel): string => {
    switch (level) {
      case "all":
        return "Tous les messages";
      case "mentions":
        return "Seulement les mentions";
      case "nothing":
        return "Rien";
    }
  },
  muteChannel: "Couper le salon",
  mute: {
    mute: "Couper",
    unmute: "Réactiver",
    muteChannel: "Couper le salon",
    unmuteChannel: "Réactiver le salon",
    muteChat: "Couper la conversation",
    unmuteChat: "Réactiver la conversation",
    duration: (duration: MuteDuration): string => {
      switch (duration) {
        case "15m":
          return "15 minutes";
        case "1h":
          return "1 heure";
        case "8h":
          return "8 heures";
        case "24h":
          return "24 heures";
        case "forever":
          return "Jusqu'à ce que je réactive";
      }
    },
    /** `remaining` is null for a mute that lasts until it is turned back on. */
    status: (remaining: { unit: "minutes" | "hours"; amount: number } | null): string =>
      remaining === null
        ? "Coupé \u{b7} jusqu'à ce que tu réactives"
        : `Coupé \u{b7} ${remaining.amount} ${remaining.unit === "minutes" ? "min" : "h"} ${
            new Intl.PluralRules("fr-FR").select(remaining.amount) === "one"
              ? "restante"
              : "restantes"
          }`,
  },
  conversationGone: "Cette conversation n'est plus disponible.",
  muteLimitReached: "Trop de Spaces ou de salons en sourdine. Réactive-en un pour en mettre un autre en sourdine.",
  toast: {
    newMessage: "Nouveau message",
    newMention: "Nouvelle mention",
    inviteLink: "Lien d'invitation",
    friendCode: "Code d'ami",
    code: "Code",
    newMessages: (count: string): string => {
      const plural = new Intl.PluralRules("fr-FR").select(Number(count.replace(/\s/g, "")));
      return plural === "one" ? `${count} nouveau message` : `${count} nouveaux messages`;
    },
    summaryBody: (count: string, text: string): string => {
      const plural = new Intl.PluralRules("fr-FR").select(Number(count.replace(/\s/g, "")));
      return plural === "one"
        ? `${count} nouveau message \u{00b7} ${text}`
        : `${count} nouveaux messages \u{00b7} ${text}`;
    },
    channelTitle: (spaceName: string, channelName: string): string =>
      `${spaceName} \u{203a} #${channelName}`,
    channelOnlyTitle: (channelName: string): string => `#${channelName}`,
    channelBody: (sender: string, text: string): string => `${sender} : ${text}`,
    mentionBody: (sender: string, text: string): string => `${sender} t'a mentionné : ${text}`,
    unknownActor: "Personne inconnue",
    friendRequestTitle: "Nouvelle demande d'ami",
    friendRequestBody: (name: string): string => `${name} veut être ton ami.`,
    friendRequestsTitle: "Nouvelles demandes d'ami",
    friendRequestsBody: (count: string): string => {
      const plural = new Intl.PluralRules("fr-FR").select(Number(count.replace(/\s/g, "")));
      return plural === "one"
        ? `${count} personne veut être ton amie.`
        : `${count} personnes veulent être tes amies.`;
    },
    friendAcceptedTitle: "Demande d'ami acceptée",
    friendAcceptedBody: (name: string): string => `${name} a accepté ta demande d'ami.`,
    lockedTitle: "Yappers",
    lockedBody: "Tu as de l'activité. Déverrouille Yappers pour la voir.",
    untitledGroup: "Conversation de groupe",
  },
};
