import { commandErrorMessage } from "../../commandErrors";
// Catalog for DM voice calls (`docs/design/dm-calls.md`, test round 1 wave 3): the call button in a
// direct conversation's header, the incoming call card, the calling and in-call view in the
// conversation, the call panel in the nav footer, the call lines in the timeline, the quiet
// notices, the questions asked before one call ends another (`callArbiter.ts`), and the system
// notification. Mute, deafen, the voice settings and the media errors keep the voice catalog's
// words: a call is the same audio as a voice channel.

import type { DmCallDirection, DmCallOutcome } from "../../../bridge/dmCallsBridge";

export const callsMessages = {
  authorizationEnded: {
    blocked_locally: "L'appel s'est terminé parce que tu as bloqué cette personne.",
    contact_ended: "L'appel s'est terminé parce que cette amitié n'est plus active.",
    authority_changed: "L'appel s'est terminé parce que les permissions ont changé.",
  },
  // No device of the callee could be rung, and one runs a build without calls.
  peerNeedsUpdate: (name: string) => `${name} doit mettre à jour Yappers pour cela.`,
  // The call button in the conversation header.
  startCall: (name: string) => `Lancer un appel vocal avec ${name}`,
  startVideoCall: (name: string) => `Appeler ${name} en vidéo`,
  incomingVideoCall: "Appel vidéo entrant",
  noticeMissedVideo: (name: string) => `Appel vidéo manqué de ${name}`,
  missedVideoCall: "Appel vidéo manqué",
  notificationVideoTitle: (name: string) => `Appel vidéo entrant de ${name}`,
  callingThem: (name: string) => `Appel vers ${name}…`,
  theyAreCalling: (name: string) => `${name} t'appelle`,
  inCallWith: (name: string) => `En appel avec ${name}`,
  callOffline: "Les appels nécessitent une connexion",

  // The incoming call card.
  incomingLabel: "Appel entrant",
  incomingCaption: "Appel vocal entrant",
  allowMicrophone: "Autoriser le micro",
  allowCamera: "Autoriser la caméra",
  microphoneDenied: "L'accès au micro est nécessaire pour les appels",
  microphoneDeniedInCall: "L'accès au micro est désactivé",
  cameraDeniedVoiceOnly: "L'accès à la caméra est désactivé. Cet appel se fait en vocal seulement.",
  accept: "Accepter",
  decline: "Refuser",
  acceptCall: (name: string) => `Accepter l'appel de ${name}`,
  declineCall: (name: string) => `Refuser l'appel de ${name}`,
  acceptLeaves: (channel: string) => `Accepter te fait quitter ${channel}`,
  acceptLeavesUnknown: "Accepter te fait quitter ton salon vocal",
  acceptLeavesStopsStream: (channel: string) =>
    `Accepter te fait quitter ${channel} et arrête ton partage`,
  acceptLeavesUnknownStopsStream: "Accepter te fait quitter ton salon vocal et arrête ton partage",

  // The calling and in-call view in the conversation.
  stageLabel: (name: string) => `Appel vocal avec ${name}`,
  enlargeCall: "Agrandir l'appel",
  shrinkCall: "Réduire l'appel",
  backToChat: "Retour à la conversation",
  calling: "Appel…",
  ringing: "Sonnerie…",
  connecting: "Connexion…",
  inCall: "En appel",
  cancelCall: "Annuler",
  cancelCallLabel: (name: string) => `Annuler l'appel vers ${name}`,
  hangUp: "Raccrocher",
  hangUpLabel: (name: string) => `Raccrocher avec ${name}`,

  // The call panel in the nav footer.
  panelLabel: "Appel vocal",
  panelPlace: "Message privé",
  panelEnd: "Terminer",
  showCall: "Afficher l'appel",
  panelCalling: (name: string) => `Appel vers ${name}…`,
  panelRinging: (name: string) => `Sonnerie chez ${name}…`,
  panelConnecting: (name: string) => `Connexion à ${name}…`,
  panelInCall: (name: string) => `En appel avec ${name}`,
  openConversation: (name: string) => `Ouvrir la conversation avec ${name}`,

  // The timeline: one line per call this device made or got. A completed call names its length.
  callLine: (outcome: DmCallOutcome, direction: DmCallDirection, length: string): string => {
    const incoming = direction === "incoming";
    switch (outcome) {
      case "completed":
        return `Appel, ${length}`;
      case "missed":
        return "Appel manqué";
      case "no_answer":
        return "Pas de réponse";
      case "declined":
        return incoming ? "Tu as refusé" : "Refusé";
      case "declined_try_later":
        return "Refusé. Réessaie plus tard.";
      case "busy":
        return incoming ? "Appel manqué (tu étais occupé)" : "Occupé";
      case "unavailable":
        return "Impossible de les joindre";
      case "cancelled":
        return "Annulé";
      case "answered_elsewhere":
        return "Pris sur un autre appareil";
      case "failed":
        return "Échec de l'appel";
    }
  },

  // Quiet notices, in a toast.
  noticeBusyIncoming: (name: string) => `${name} a appelé pendant que tu étais en appel`,
  noticeNoAnswer: (name: string) => `${name} n'a pas répondu`,
  noticeDeclined: (name: string) => `${name} a refusé l'appel`,
  noticeDeclinedTryLater: (name: string) => `${name} a refusé. Réessaie plus tard.`,
  noticeBusy: (name: string) => `${name} est dans un autre appel`,
  noticeUnavailable: (name: string) => `${name} est injoignable pour le moment`,
  noticeMissed: (name: string) => `Appel manqué de ${name}`,
  noticeFailed: (name: string) => `L'appel avec ${name} s'est terminé de façon inattendue`,
  noticeHandledElsewhere: "Appel pris sur un autre appareil",
  noticeVoiceLostSpace: (channel: string, space: string) =>
    `L'appel vocal dans ${channel} s'est terminé : tu n'es plus dans ${space}.`,
  noticeVoiceLostChannel: (channel: string) =>
    `L'appel vocal dans ${channel} s'est terminé : le salon n'est plus disponible.`,
  noticeVoiceLost: (channel: string) => `L'appel vocal dans ${channel} s'est terminé.`,
  noticeVoiceLostUnknown: "L'appel vocal s'est terminé.",
  noticeVoiceConnectionLost: "Appel terminé : connexion perdue",
  noticeAudioDeviceLost:
    "Ton micro ou ton haut-parleur s'est arrêté. Il se reconnectera dès son retour.",
  noticeAudioDeviceFallback: "Ton appareil audio a disparu. Utilisation de la sortie par défaut du système jusqu'à son retour.",
  noticeAudioDeviceBack: "Ton appareil audio est revenu.",
  noticeNoMicrophone: "Aucun micro trouvé. Tu restes muet jusqu'à ce que tu en branches un.",

  // The call's own notice while its audio devices do not run (`CallAudioNotice`).
  audioNoticeLabel: "Son de l'appel",
  audioDownBusy: "Ton micro et tes haut-parleurs n'ont pas pu démarrer. Une autre appli les utilise peut-être.",
  audioDownNotFound: "Aucun micro ni haut-parleur trouvé. Branches-en un ou choisis-en un autre.",
  audioDownPermission: "Yappers n'a pas le droit d'utiliser le micro. Autorise-le dans les réglages de confidentialité du système.",
  audioDownFormat: "Ton appareil audio ne s'ouvre dans aucun format utilisable par Yappers. Choisis-en un autre.",
  audioDownUnknown: "Ton micro et tes haut-parleurs n'ont pas pu démarrer.",
  audioDownUnsupported: "La voix n'est pas encore prise en charge sur cet appareil.",
  audioNoMicrophone: "Tu entends les autres, mais eux ne t'entendent pas. Aucun micro trouvé.",
  audioRetrying: "Nouvel essai…",
  audioTryAgain: "Réessayer",
  audioSettings: "Réglages audio",

  // The questions asked before one call ends another (`callArbiter.ts`).
  askLeaveAndCall: (channel: string, name: string) => `Quitter ${channel} et appeler ${name} ?`,
  askHangUpAndCall: (current: string, name: string) => `Raccrocher avec ${current} et appeler ${name} ?`,
  askCancelAndCall: (current: string, name: string) =>
    `Annuler l'appel vers ${current} et appeler ${name} ?`,
  askDeclineAndCall: (caller: string, name: string) =>
    `Refuser l'appel de ${caller} et appeler ${name} ?`,
  askLeaveDeclineAndCall: (channel: string, caller: string, name: string) =>
    `Quitter ${channel}, refuser l'appel de ${caller} et appeler ${name} ?`,
  askCancelAndJoin: (name: string, channel: string) =>
    `Annuler l'appel vers ${name} et rejoindre ${channel} ?`,
  askHangUpAndJoin: (name: string, channel: string) =>
    `Raccrocher avec ${name} et rejoindre ${channel} ?`,
  askStopStreamAndMove: (channel: string) => `Changer de salon arrête ton partage. Rejoindre ${channel} ?`,
  askDescriptionStopStream: "Ton partage d'écran s'arrête quand tu quittes ce salon vocal.",
  askAlsoStopsStream: "Ton partage d'écran s'arrête aussi.",
  askDescriptionLeave: (channel: string) =>
    `Un appel à la fois. Tu quittes d'abord ${channel}.`,
  askDescriptionHangUp: (current: string) =>
    `Un appel à la fois. Ton appel avec ${current} se termine d'abord.`,
  askDescriptionCancel: (current: string) =>
    `Un appel à la fois. Ton appel vers ${current} est annulé d'abord.`,
  askDescriptionDecline: (caller: string) =>
    `Un appel à la fois. L'appel de ${caller} est refusé d'abord.`,
  askDescriptionLeaveDecline: (channel: string, caller: string) =>
    `Un appel à la fois. Tu quittes ${channel} et refuses l'appel de ${caller} d'abord.`,
  confirmLeaveAndCall: "Quitter et appeler",
  confirmHangUpAndCall: "Raccrocher et appeler",
  confirmCancelAndCall: "Annuler et appeler",
  confirmDeclineAndCall: "Refuser et appeler",
  confirmLeaveDeclineAndCall: "Quitter, refuser, appeler",
  confirmCancelAndJoin: "Annuler et rejoindre",
  confirmHangUpAndJoin: "Raccrocher et rejoindre",
  confirmStopStreamAndMove: "Arrêter et rejoindre",
  unknownChannel: "ce salon vocal",
  askChanged: "Ton appel a changé pendant ta décision. Réessaie.",
  endFailed: "L'appel en cours ne s'est pas terminé. Réessaie.",
  ringGone: "Cet appel s'est terminé avant que tu puisses répondre.",

  // What else the question of a destructive action ends (`callImpact.ts`): the Space's call, and a
  // person's calls. The channel is `null` while this device does not know its name.
  endsCall: (channel: string | null) =>
    channel === null ? "Cela termine ton appel." : `Cela termine ton appel dans ${channel}.`,
  endsCallAndStream: (channel: string | null) =>
    channel === null
      ? "Cela termine ton appel et arrête ton partage."
      : `Cela termine ton appel dans ${channel} et arrête ton partage.`,
  endsCallWith: (name: string) => `Cela termine aussi ton appel avec ${name}.`,
  declinesCallFrom: (name: string) => `Cela refuse aussi l'appel de ${name}.`,
  stopsWatching: (name: string) => `Cela arrête aussi le partage que tu regardes depuis ${name}.`,

  // The system notification for a ring (the name is left out when message content is hidden).
  notificationTitle: (name: string) => `Appel entrant de ${name}`,
  notificationTitleHidden: "Appel entrant",
  notificationBody: "Ouvre Yappers pour répondre ou refuser.",

  errorMessage: (code: string): string => commandErrorMessage("fr", code, "calls.errorMessage"),
} as const;
