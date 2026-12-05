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
    blocked_locally: "Der Anruf endete, weil du diese Person blockiert hast.",
    contact_ended: "Der Anruf endete, weil diese Freundschaft nicht mehr aktiv ist.",
    authority_changed: "Der Anruf endete, weil sich die Berechtigungen geändert haben.",
  },
  // No device of the callee could be rung, and one runs a build without calls.
  peerNeedsUpdate: (name: string) => `${name} muss Yappers dafür aktualisieren.`,
  // The call button in the conversation header.
  startCall: (name: string) => `Starte einen Sprachanruf mit ${name}`,
  startVideoCall: (name: string) => `Videoanruf mit ${name}`,
  incomingVideoCall: "Eingehender Videoanruf",
  noticeMissedVideo: (name: string) => `Verpasster Videoanruf von ${name}`,
  missedVideoCall: "Verpasster Videoanruf",
  notificationVideoTitle: (name: string) => `Eingehender Videoanruf von ${name}`,
  callingThem: (name: string) => `${name} wird angerufen…`,
  theyAreCalling: (name: string) => `${name} ruft dich an`,
  inCallWith: (name: string) => `Im Anruf mit ${name}`,
  callOffline: "Anrufe brauchen eine Verbindung",

  // The incoming call card.
  incomingLabel: "Eingehender Anruf",
  incomingCaption: "Eingehender Sprachanruf",
  allowMicrophone: "Mikrofon erlauben",
  allowCamera: "Kamera erlauben",
  microphoneDenied: "Für Anrufe ist Mikrofonzugriff nötig",
  microphoneDeniedInCall: "Mikrofonzugriff ist aus",
  cameraDeniedVoiceOnly: "Kamerazugriff ist aus. Dieser Anruf nutzt nur Sprache.",
  accept: "Annehmen",
  decline: "Ablehnen",
  acceptCall: (name: string) => `Anruf von ${name} annehmen`,
  declineCall: (name: string) => `Anruf von ${name} ablehnen`,
  acceptLeaves: (channel: string) => `Beim Annehmen verlässt du ${channel}`,
  acceptLeavesUnknown: "Beim Annehmen verlässt du deinen Sprachkanal",
  acceptLeavesStopsStream: (channel: string) =>
    `Beim Annehmen verlässt du ${channel} und dein Stream endet`,
  acceptLeavesUnknownStopsStream: "Beim Annehmen verlässt du deinen Sprachkanal und dein Stream endet",

  // The calling and in-call view in the conversation.
  stageLabel: (name: string) => `Sprachanruf mit ${name}`,
  enlargeCall: "Anruf vergrößern",
  shrinkCall: "Anruf verkleinern",
  backToChat: "Zurück zum Chat",
  calling: "Wird angerufen…",
  ringing: "Klingelt…",
  connecting: "Verbinden…",
  inCall: "Im Anruf",
  cancelCall: "Abbrechen",
  cancelCallLabel: (name: string) => `Anruf an ${name} abbrechen`,
  hangUp: "Auflegen",
  hangUpLabel: (name: string) => `Anruf mit ${name} beenden`,

  // The call panel in the nav footer.
  panelLabel: "Sprachanruf",
  panelPlace: "Direktnachricht",
  panelEnd: "Beenden",
  showCall: "Anruf anzeigen",
  panelCalling: (name: string) => `${name} wird angerufen…`,
  panelRinging: (name: string) => `Es klingelt bei ${name}…`,
  panelConnecting: (name: string) => `Verbindung zu ${name}…`,
  panelInCall: (name: string) => `Im Anruf mit ${name}`,
  openConversation: (name: string) => `Unterhaltung mit ${name} öffnen`,

  // The timeline: one line per call this device made or got. A completed call names its length.
  callLine: (outcome: DmCallOutcome, direction: DmCallDirection, length: string): string => {
    const incoming = direction === "incoming";
    switch (outcome) {
      case "completed":
        return `Anruf, ${length}`;
      case "missed":
        return "Verpasster Anruf";
      case "no_answer":
        return "Keine Antwort";
      case "declined":
        return incoming ? "Du hast abgelehnt" : "Abgelehnt";
      case "declined_try_later":
        return "Abgelehnt. Versuche es später erneut.";
      case "busy":
        return incoming ? "Verpasster Anruf (du warst beschäftigt)" : "Beschäftigt";
      case "unavailable":
        return "Nicht erreichbar";
      case "cancelled":
        return "Abgebrochen";
      case "answered_elsewhere":
        return "Auf einem anderen Gerät angenommen";
      case "failed":
        return "Anruf fehlgeschlagen";
    }
  },

  // Quiet notices, in a toast.
  noticeBusyIncoming: (name: string) => `${name} hat angerufen, während du in einem Anruf warst`,
  noticeNoAnswer: (name: string) => `${name} hat nicht geantwortet`,
  noticeDeclined: (name: string) => `${name} hat den Anruf abgelehnt`,
  noticeDeclinedTryLater: (name: string) => `${name} hat abgelehnt. Versuche es später erneut.`,
  noticeBusy: (name: string) => `${name} ist in einem anderen Anruf`,
  noticeUnavailable: (name: string) => `${name} ist gerade nicht erreichbar`,
  noticeMissed: (name: string) => `Verpasster Anruf von ${name}`,
  noticeFailed: (name: string) => `Der Anruf mit ${name} endete unerwartet`,
  noticeHandledElsewhere: "Anruf auf einem anderen Gerät angenommen",
  noticeVoiceLostSpace: (channel: string, space: string) =>
    `Der Sprachanruf in ${channel} endete: Du bist nicht mehr in ${space}.`,
  noticeVoiceLostChannel: (channel: string) =>
    `Der Sprachanruf in ${channel} endete: Der Kanal ist nicht mehr verfügbar.`,
  noticeVoiceLost: (channel: string) => `Der Sprachanruf in ${channel} endete.`,
  noticeVoiceLostUnknown: "Der Sprachanruf endete.",
  noticeVoiceConnectionLost: "Anruf beendet: Verbindung verloren",
  noticeAudioDeviceLost:
    "Dein Mikrofon oder Lautsprecher ist ausgefallen. Es verbindet sich wieder, sobald es zurück ist.",
  noticeAudioDeviceFallback: "Dein Audiogerät ist weg. Bis es zurück ist, wird das Systemstandardgerät verwendet.",
  noticeAudioDeviceBack: "Dein Audiogerät ist wieder da.",
  noticeNoMicrophone: "Kein Mikrofon gefunden. Du bleibst stummgeschaltet, bis du eines anschließt.",

  // The call's own notice while its audio devices do not run (`CallAudioNotice`).
  audioNoticeLabel: "Ton im Anruf",
  audioDownBusy: "Mikrofon und Lautsprecher konnten nicht starten. Vielleicht nutzt sie eine andere App.",
  audioDownNotFound: "Kein Mikrofon oder Lautsprecher gefunden. Schließ eins an oder wähl ein anderes.",
  audioDownPermission: "Yappers darf das Mikrofon nicht nutzen. Erlaub es in den Datenschutzeinstellungen deines Systems.",
  audioDownFormat: "Dein Audiogerät startet in keinem Format, das Yappers nutzen kann. Wähl ein anderes.",
  audioDownUnknown: "Mikrofon und Lautsprecher konnten nicht starten.",
  audioDownUnsupported: "Sprachanrufe werden auf diesem Gerät noch nicht unterstützt.",
  audioNoMicrophone: "Du hörst die anderen, aber sie hören dich nicht. Kein Mikrofon gefunden.",
  audioRetrying: "Neuer Versuch…",
  audioTryAgain: "Erneut versuchen",
  audioSettings: "Audioeinstellungen",

  // The questions asked before one call ends another (`callArbiter.ts`).
  askLeaveAndCall: (channel: string, name: string) => `${channel} verlassen und ${name} anrufen?`,
  askHangUpAndCall: (current: string, name: string) => `Anruf mit ${current} beenden und ${name} anrufen?`,
  askCancelAndCall: (current: string, name: string) =>
    `Anruf an ${current} abbrechen und ${name} anrufen?`,
  askDeclineAndCall: (caller: string, name: string) =>
    `Anruf von ${caller} ablehnen und ${name} anrufen?`,
  askLeaveDeclineAndCall: (channel: string, caller: string, name: string) =>
    `${channel} verlassen, Anruf von ${caller} ablehnen und ${name} anrufen?`,
  askCancelAndJoin: (name: string, channel: string) =>
    `Anruf an ${name} abbrechen und ${channel} beitreten?`,
  askHangUpAndJoin: (name: string, channel: string) =>
    `Anruf mit ${name} beenden und ${channel} beitreten?`,
  askStopStreamAndMove: (channel: string) => `Beim Wechseln endet dein Stream. Zu ${channel} wechseln?`,
  askDescriptionStopStream: "Deine Bildschirmfreigabe endet, wenn du diesen Sprachkanal verlässt.",
  askAlsoStopsStream: "Deine Bildschirmfreigabe endet ebenfalls.",
  askDescriptionLeave: (channel: string) =>
    `Immer nur ein Anruf. Du verlässt zuerst ${channel}.`,
  askDescriptionHangUp: (current: string) =>
    `Immer nur ein Anruf. Dein Anruf mit ${current} endet zuerst.`,
  askDescriptionCancel: (current: string) =>
    `Immer nur ein Anruf. Dein Anruf an ${current} wird zuerst abgebrochen.`,
  askDescriptionDecline: (caller: string) =>
    `Immer nur ein Anruf. Der Anruf von ${caller} wird zuerst abgelehnt.`,
  askDescriptionLeaveDecline: (channel: string, caller: string) =>
    `Immer nur ein Anruf. Du verlässt zuerst ${channel} und lehnst ${caller} ab.`,
  confirmLeaveAndCall: "Verlassen und anrufen",
  confirmHangUpAndCall: "Auflegen und anrufen",
  confirmCancelAndCall: "Abbrechen und anrufen",
  confirmDeclineAndCall: "Ablehnen und anrufen",
  confirmLeaveDeclineAndCall: "Verlassen, ablehnen, anrufen",
  confirmCancelAndJoin: "Abbrechen und beitreten",
  confirmHangUpAndJoin: "Auflegen und beitreten",
  confirmStopStreamAndMove: "Beenden und wechseln",
  unknownChannel: "diesen Sprachkanal",
  askChanged: "Dein Anruf hat sich geändert, während du überlegt hast. Versuche es erneut.",
  endFailed: "Der aktuelle Anruf wurde nicht beendet. Versuche es erneut.",
  ringGone: "Dieser Anruf endete, bevor du antworten konntest.",

  // What else the question of a destructive action ends (`callImpact.ts`): the Space's call, and a
  // person's calls. The channel is `null` while this device does not know its name.
  endsCall: (channel: string | null) =>
    channel === null ? "Das beendet deinen Anruf." : `Das beendet deinen Anruf in ${channel}.`,
  endsCallAndStream: (channel: string | null) =>
    channel === null
      ? "Das beendet deinen Anruf und stoppt deinen Stream."
      : `Das beendet deinen Anruf in ${channel} und stoppt deinen Stream.`,
  endsCallWith: (name: string) => `Das beendet auch deinen Anruf mit ${name}.`,
  declinesCallFrom: (name: string) => `Das lehnt auch den Anruf von ${name} ab.`,
  stopsWatching: (name: string) => `Das beendet auch den Stream, den du von ${name} ansiehst.`,

  // The system notification for a ring (the name is left out when message content is hidden).
  notificationTitle: (name: string) => `Eingehender Anruf von ${name}`,
  notificationTitleHidden: "Eingehender Anruf",
  notificationBody: "Öffne Yappers, um anzunehmen oder abzulehnen.",

  errorMessage: (code: string): string => commandErrorMessage("de", code, "calls.errorMessage"),
} as const;
