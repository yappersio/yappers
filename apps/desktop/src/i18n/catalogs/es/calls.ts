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
    blocked_locally: "La llamada terminó porque bloqueaste a esta persona.",
    contact_ended: "La llamada terminó porque esta amistad ya no está activa.",
    authority_changed: "La llamada terminó porque cambiaron los permisos.",
  },
  // No device of the callee could be rung, and one runs a build without calls.
  peerNeedsUpdate: (name: string) => `${name} necesita actualizar Yappers para esto.`,
  // The call button in the conversation header.
  startCall: (name: string) => `Iniciar una llamada de voz con ${name}`,
  startVideoCall: (name: string) => `Videollamada con ${name}`,
  incomingVideoCall: "Videollamada entrante",
  noticeMissedVideo: (name: string) => `Videollamada perdida de ${name}`,
  missedVideoCall: "Videollamada perdida",
  notificationVideoTitle: (name: string) => `Videollamada entrante de ${name}`,
  callingThem: (name: string) => `Llamando a ${name}…`,
  theyAreCalling: (name: string) => `${name} te está llamando`,
  inCallWith: (name: string) => `En llamada con ${name}`,
  callOffline: "Las llamadas necesitan conexión",

  // The incoming call card.
  incomingLabel: "Llamada entrante",
  incomingCaption: "Llamada de voz entrante",
  allowMicrophone: "Permitir micrófono",
  allowCamera: "Permitir cámara",
  microphoneDenied: "Hace falta acceso al micrófono para las llamadas",
  microphoneDeniedInCall: "El acceso al micrófono está desactivado",
  cameraDeniedVoiceOnly: "El acceso a la cámara está desactivado. Esta llamada solo usa voz.",
  accept: "Aceptar",
  decline: "Rechazar",
  acceptCall: (name: string) => `Aceptar la llamada de ${name}`,
  declineCall: (name: string) => `Rechazar la llamada de ${name}`,
  acceptLeaves: (channel: string) => `Aceptar te saca de ${channel}`,
  acceptLeavesUnknown: "Aceptar te saca de tu canal de voz",
  acceptLeavesStopsStream: (channel: string) =>
    `Aceptar te saca de ${channel} y detiene tu transmisión`,
  acceptLeavesUnknownStopsStream: "Aceptar te saca de tu canal de voz y detiene tu transmisión",

  // The calling and in-call view in the conversation.
  stageLabel: (name: string) => `Llamada de voz con ${name}`,
  enlargeCall: "Ampliar llamada",
  shrinkCall: "Reducir llamada",
  backToChat: "Volver al chat",
  calling: "Llamando…",
  ringing: "Sonando…",
  connecting: "Conectando…",
  inCall: "En llamada",
  cancelCall: "Cancelar",
  cancelCallLabel: (name: string) => `Cancelar la llamada a ${name}`,
  hangUp: "Colgar",
  hangUpLabel: (name: string) => `Colgar con ${name}`,

  // The call panel in the nav footer.
  panelLabel: "Llamada de voz",
  panelPlace: "Mensaje directo",
  panelEnd: "Finalizar",
  showCall: "Mostrar llamada",
  panelCalling: (name: string) => `Llamando a ${name}…`,
  panelRinging: (name: string) => `Esperando respuesta de ${name}…`,
  panelConnecting: (name: string) => `Conectando con ${name}…`,
  panelInCall: (name: string) => `En llamada con ${name}`,
  openConversation: (name: string) => `Abrir la conversación con ${name}`,

  // The timeline: one line per call this device made or got. A completed call names its length.
  callLine: (outcome: DmCallOutcome, direction: DmCallDirection, length: string): string => {
    const incoming = direction === "incoming";
    switch (outcome) {
      case "completed":
        return `Llamada, ${length}`;
      case "missed":
        return "Llamada perdida";
      case "no_answer":
        return "Sin respuesta";
      case "declined":
        return incoming ? "Rechazaste la llamada" : "Rechazada";
      case "declined_try_later":
        return "Rechazada. Inténtalo más tarde.";
      case "busy":
        return incoming ? "Llamada perdida (estabas en otra llamada)" : "Ocupado";
      case "unavailable":
        return "No se pudo contactar";
      case "cancelled":
        return "Cancelada";
      case "answered_elsewhere":
        return "Atendida en otro dispositivo";
      case "failed":
        return "La llamada falló";
    }
  },

  // Quiet notices, in a toast.
  noticeBusyIncoming: (name: string) => `${name} llamó mientras estabas en una llamada`,
  noticeNoAnswer: (name: string) => `${name} no respondió`,
  noticeDeclined: (name: string) => `${name} rechazó la llamada`,
  noticeDeclinedTryLater: (name: string) => `${name} la rechazó. Inténtalo más tarde.`,
  noticeBusy: (name: string) => `${name} está en otra llamada`,
  noticeUnavailable: (name: string) => `${name} no está disponible ahora`,
  noticeMissed: (name: string) => `Llamada perdida de ${name}`,
  noticeFailed: (name: string) => `La llamada con ${name} terminó de forma inesperada`,
  noticeHandledElsewhere: "Llamada atendida en otro dispositivo",
  noticeVoiceLostSpace: (channel: string, space: string) =>
    `La llamada de voz en ${channel} terminó: ya no estás en ${space}.`,
  noticeVoiceLostChannel: (channel: string) =>
    `La llamada de voz en ${channel} terminó: el canal ya no está disponible.`,
  noticeVoiceLost: (channel: string) => `La llamada de voz en ${channel} terminó.`,
  noticeVoiceLostUnknown: "La llamada de voz terminó.",
  noticeVoiceConnectionLost: "Llamada terminada: se perdió la conexión",
  noticeAudioDeviceLost:
    "Tu micrófono o altavoz se detuvo. Se reconectará cuando vuelva.",
  noticeAudioDeviceFallback: "Tu dispositivo de audio desapareció. Se usa el predeterminado del sistema hasta que vuelva.",
  noticeAudioDeviceBack: "Tu dispositivo de audio volvió.",
  noticeNoMicrophone: "No se encontró ningún micrófono. Seguirás silenciado hasta que conectes uno.",

  // The call's own notice while its audio devices do not run (`CallAudioNotice`).
  audioNoticeLabel: "Audio de la llamada",
  audioDownBusy: "Tu micrófono y altavoces no pudieron iniciarse. Puede que otra app los esté usando.",
  audioDownNotFound: "No se encontró micrófono ni altavoz. Conecta uno o elige otro.",
  audioDownPermission: "Yappers no tiene permiso para usar el micrófono. Permíteselo en los ajustes de privacidad del sistema.",
  audioDownFormat: "Tu dispositivo de audio no abre en un formato que Yappers pueda usar. Elige otro.",
  audioDownUnknown: "Tu micrófono y altavoces no pudieron iniciarse.",
  audioDownUnsupported: "La voz aún no es compatible con este dispositivo.",
  audioNoMicrophone: "Oyes a los demás, pero ellos no te oyen. No se encontró micrófono.",
  audioRetrying: "Reintentando…",
  audioTryAgain: "Reintentar",
  audioSettings: "Ajustes de audio",

  // The questions asked before one call ends another (`callArbiter.ts`).
  askLeaveAndCall: (channel: string, name: string) => `¿Salir de ${channel} y llamar a ${name}?`,
  askHangUpAndCall: (current: string, name: string) => `¿Colgar con ${current} y llamar a ${name}?`,
  askCancelAndCall: (current: string, name: string) =>
    `¿Cancelar la llamada a ${current} y llamar a ${name}?`,
  askDeclineAndCall: (caller: string, name: string) =>
    `¿Rechazar la llamada de ${caller} y llamar a ${name}?`,
  askLeaveDeclineAndCall: (channel: string, caller: string, name: string) =>
    `¿Salir de ${channel}, rechazar la llamada de ${caller} y llamar a ${name}?`,
  askCancelAndJoin: (name: string, channel: string) =>
    `¿Cancelar la llamada a ${name} y unirse a ${channel}?`,
  askHangUpAndJoin: (name: string, channel: string) =>
    `¿Colgar con ${name} y unirse a ${channel}?`,
  askStopStreamAndMove: (channel: string) => `Moverte detiene tu transmisión. ¿Moverte a ${channel}?`,
  askDescriptionStopStream: "Tu uso compartido de pantalla termina cuando sales de este canal de voz.",
  askAlsoStopsStream: "Tu uso compartido de pantalla también se detiene.",
  askDescriptionLeave: (channel: string) =>
    `Solo una llamada a la vez. Primero sales de ${channel}.`,
  askDescriptionHangUp: (current: string) =>
    `Solo una llamada a la vez. Tu llamada con ${current} termina primero.`,
  askDescriptionCancel: (current: string) =>
    `Solo una llamada a la vez. Tu llamada a ${current} se cancela primero.`,
  askDescriptionDecline: (caller: string) =>
    `Solo una llamada a la vez. La llamada de ${caller} se rechaza primero.`,
  askDescriptionLeaveDecline: (channel: string, caller: string) =>
    `Solo una llamada a la vez. Primero sales de ${channel} y rechazas a ${caller}.`,
  confirmLeaveAndCall: "Salir y llamar",
  confirmHangUpAndCall: "Colgar y llamar",
  confirmCancelAndCall: "Cancelar y llamar",
  confirmDeclineAndCall: "Rechazar y llamar",
  confirmLeaveDeclineAndCall: "Salir, rechazar, llamar",
  confirmCancelAndJoin: "Cancelar y unirse",
  confirmHangUpAndJoin: "Colgar y unirse",
  confirmStopStreamAndMove: "Detener y mover",
  unknownChannel: "este canal de voz",
  askChanged: "Tu llamada cambió mientras decidías. Inténtalo de nuevo.",
  endFailed: "La llamada actual no terminó. Inténtalo de nuevo.",
  ringGone: "Esa llamada terminó antes de que pudieras responder.",

  // What else the question of a destructive action ends (`callImpact.ts`): the Space's call, and a
  // person's calls. The channel is `null` while this device does not know its name.
  endsCall: (channel: string | null) =>
    channel === null ? "Esto termina tu llamada." : `Esto termina tu llamada en ${channel}.`,
  endsCallAndStream: (channel: string | null) =>
    channel === null
      ? "Esto termina tu llamada y detiene tu transmisión."
      : `Esto termina tu llamada en ${channel} y detiene tu transmisión.`,
  endsCallWith: (name: string) => `Esto también termina tu llamada con ${name}.`,
  declinesCallFrom: (name: string) => `Esto también rechaza la llamada de ${name}.`,
  stopsWatching: (name: string) => `Esto también detiene la transmisión que estás viendo de ${name}.`,

  // The system notification for a ring (the name is left out when message content is hidden).
  notificationTitle: (name: string) => `Llamada entrante de ${name}`,
  notificationTitleHidden: "Llamada entrante",
  notificationBody: "Abre Yappers para responder o rechazar.",

  errorMessage: (code: string): string => commandErrorMessage("en", code, "calls.errorMessage"),
} as const;
