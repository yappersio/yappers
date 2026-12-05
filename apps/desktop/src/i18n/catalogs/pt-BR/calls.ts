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
    blocked_locally: "A chamada terminou porque você bloqueou esta pessoa.",
    contact_ended: "A chamada terminou porque esta amizade não está mais ativa.",
    authority_changed: "A chamada terminou porque as permissões mudaram.",
  },
  // No device of the callee could be rung, and one runs a build without calls.
  peerNeedsUpdate: (name: string) => `${name} precisa atualizar o Yappers para isso.`,
  // The call button in the conversation header.
  startCall: (name: string) => `Iniciar uma chamada de voz com ${name}`,
  startVideoCall: (name: string) => `Chamada de vídeo com ${name}`,
  incomingVideoCall: "Chamada de vídeo recebida",
  noticeMissedVideo: (name: string) => `Chamada de vídeo perdida de ${name}`,
  missedVideoCall: "Chamada de vídeo perdida",
  notificationVideoTitle: (name: string) => `Chamada de vídeo recebida de ${name}`,
  callingThem: (name: string) => `Chamando ${name}…`,
  theyAreCalling: (name: string) => `${name} está ligando para você`,
  inCallWith: (name: string) => `Em chamada com ${name}`,
  callOffline: "Chamadas precisam de conexão",

  // The incoming call card.
  incomingLabel: "Chamada recebida",
  incomingCaption: "Chamada de voz recebida",
  allowMicrophone: "Permitir microfone",
  allowCamera: "Permitir câmera",
  microphoneDenied: "O acesso ao microfone é necessário para chamadas",
  microphoneDeniedInCall: "O acesso ao microfone está desativado",
  cameraDeniedVoiceOnly: "O acesso à câmera está desativado. Esta chamada usa somente voz.",
  accept: "Aceitar",
  decline: "Recusar",
  acceptCall: (name: string) => `Aceitar a chamada de ${name}`,
  declineCall: (name: string) => `Recusar a chamada de ${name}`,
  acceptLeaves: (channel: string) => `Aceitar sai de ${channel}`,
  acceptLeavesUnknown: "Aceitar sai do seu canal de voz",
  acceptLeavesStopsStream: (channel: string) =>
    `Aceitar sai de ${channel} e encerra sua transmissão`,
  acceptLeavesUnknownStopsStream: "Aceitar sai do seu canal de voz e encerra sua transmissão",

  // The calling and in-call view in the conversation.
  stageLabel: (name: string) => `Chamada de voz com ${name}`,
  enlargeCall: "Ampliar chamada",
  shrinkCall: "Reduzir chamada",
  backToChat: "Voltar à conversa",
  calling: "Chamando…",
  ringing: "Tocando…",
  connecting: "Conectando…",
  inCall: "Em chamada",
  cancelCall: "Cancelar",
  cancelCallLabel: (name: string) => `Cancelar a chamada para ${name}`,
  hangUp: "Desligar",
  hangUpLabel: (name: string) => `Desligar a chamada com ${name}`,

  // The call panel in the nav footer.
  panelLabel: "Chamada de voz",
  panelPlace: "Mensagem direta",
  panelEnd: "Encerrar",
  showCall: "Mostrar chamada",
  panelCalling: (name: string) => `Chamando ${name}…`,
  panelRinging: (name: string) => `Tocando para ${name}…`,
  panelConnecting: (name: string) => `Conectando a ${name}…`,
  panelInCall: (name: string) => `Em chamada com ${name}`,
  openConversation: (name: string) => `Abrir a conversa com ${name}`,

  // The timeline: one line per call this device made or got. A completed call names its length.
  callLine: (outcome: DmCallOutcome, direction: DmCallDirection, length: string): string => {
    const incoming = direction === "incoming";
    switch (outcome) {
      case "completed":
        return `Chamada, ${length}`;
      case "missed":
        return "Chamada perdida";
      case "no_answer":
        return "Sem resposta";
      case "declined":
        return incoming ? "Você recusou" : "Recusada";
      case "declined_try_later":
        return "Recusada. Tente de novo mais tarde.";
      case "busy":
        return incoming ? "Chamada perdida (você estava ocupado)" : "Ocupado";
      case "unavailable":
        return "Não foi possível alcançar";
      case "cancelled":
        return "Cancelada";
      case "answered_elsewhere":
        return "Atendida em outro dispositivo";
      case "failed":
        return "Falha na chamada";
    }
  },

  // Quiet notices, in a toast.
  noticeBusyIncoming: (name: string) => `${name} ligou enquanto você estava em uma chamada`,
  noticeNoAnswer: (name: string) => `${name} não respondeu`,
  noticeDeclined: (name: string) => `${name} recusou a chamada`,
  noticeDeclinedTryLater: (name: string) => `${name} recusou. Tente de novo mais tarde.`,
  noticeBusy: (name: string) => `${name} está em outra chamada`,
  noticeUnavailable: (name: string) => `Não é possível alcançar ${name} agora`,
  noticeMissed: (name: string) => `Chamada perdida de ${name}`,
  noticeFailed: (name: string) => `A chamada com ${name} terminou inesperadamente`,
  noticeHandledElsewhere: "Chamada atendida em outro dispositivo",
  noticeVoiceLostSpace: (channel: string, space: string) =>
    `A chamada de voz em ${channel} terminou: você não está mais em ${space}.`,
  noticeVoiceLostChannel: (channel: string) =>
    `A chamada de voz em ${channel} terminou: o canal não está mais disponível.`,
  noticeVoiceLost: (channel: string) => `A chamada de voz em ${channel} terminou.`,
  noticeVoiceLostUnknown: "A chamada de voz terminou.",
  noticeVoiceConnectionLost: "Chamada encerrada: conexão perdida",
  noticeAudioDeviceLost:
    "Seu microfone ou alto-falante parou. Ele reconecta quando voltar.",
  noticeAudioDeviceFallback: "Seu dispositivo de áudio sumiu. Usando o padrão do sistema até ele voltar.",
  noticeAudioDeviceBack: "Seu dispositivo de áudio voltou.",
  noticeNoMicrophone: "Nenhum microfone encontrado. Você fica silenciado até conectar um.",

  // The call's own notice while its audio devices do not run (`CallAudioNotice`).
  audioNoticeLabel: "Áudio da chamada",
  audioDownBusy: "Seu microfone e alto-falantes não iniciaram. Outro app pode estar usando.",
  audioDownNotFound: "Nenhum microfone ou alto-falante encontrado. Conecte um ou escolha outro.",
  audioDownPermission: "O Yappers não tem permissão para usar o microfone. Permita nas configurações de privacidade do sistema.",
  audioDownFormat: "Seu dispositivo de áudio não abre num formato que o Yappers usa. Escolha outro.",
  audioDownUnknown: "Seu microfone e alto-falantes não iniciaram.",
  audioDownUnsupported: "A voz ainda não é compatível com este dispositivo.",
  audioNoMicrophone: "Você ouve os outros, mas eles não ouvem você. Nenhum microfone encontrado.",
  audioRetrying: "Tentando de novo…",
  audioTryAgain: "Tentar de novo",
  audioSettings: "Configurações de áudio",

  // The questions asked before one call ends another (`callArbiter.ts`).
  askLeaveAndCall: (channel: string, name: string) => `Sair de ${channel} e ligar para ${name}?`,
  askHangUpAndCall: (current: string, name: string) => `Desligar com ${current} e ligar para ${name}?`,
  askCancelAndCall: (current: string, name: string) =>
    `Cancelar a chamada para ${current} e ligar para ${name}?`,
  askDeclineAndCall: (caller: string, name: string) =>
    `Recusar a chamada de ${caller} e ligar para ${name}?`,
  askLeaveDeclineAndCall: (channel: string, caller: string, name: string) =>
    `Sair de ${channel}, recusar a chamada de ${caller} e ligar para ${name}?`,
  askCancelAndJoin: (name: string, channel: string) =>
    `Cancelar a chamada para ${name} e entrar em ${channel}?`,
  askHangUpAndJoin: (name: string, channel: string) =>
    `Desligar com ${name} e entrar em ${channel}?`,
  askStopStreamAndMove: (channel: string) => `Mudar encerra sua transmissão. Mudar para ${channel}?`,
  askDescriptionStopStream: "Seu compartilhamento de tela termina quando você sai deste canal de voz.",
  askAlsoStopsStream: "Seu compartilhamento de tela também para.",
  askDescriptionLeave: (channel: string) =>
    `Uma chamada por vez. Você sai de ${channel} primeiro.`,
  askDescriptionHangUp: (current: string) =>
    `Uma chamada por vez. Sua chamada com ${current} termina primeiro.`,
  askDescriptionCancel: (current: string) =>
    `Uma chamada por vez. Sua chamada para ${current} é cancelada primeiro.`,
  askDescriptionDecline: (caller: string) =>
    `Uma chamada por vez. A chamada de ${caller} é recusada primeiro.`,
  askDescriptionLeaveDecline: (channel: string, caller: string) =>
    `Uma chamada por vez. Você sai de ${channel} e recusa ${caller} primeiro.`,
  confirmLeaveAndCall: "Sair e ligar",
  confirmHangUpAndCall: "Desligar e ligar",
  confirmCancelAndCall: "Cancelar e ligar",
  confirmDeclineAndCall: "Recusar e ligar",
  confirmLeaveDeclineAndCall: "Sair, recusar, ligar",
  confirmCancelAndJoin: "Cancelar e entrar",
  confirmHangUpAndJoin: "Desligar e entrar",
  confirmStopStreamAndMove: "Parar e mudar",
  unknownChannel: "este canal de voz",
  askChanged: "Sua chamada mudou enquanto você decidia. Tente de novo.",
  endFailed: "A chamada atual não terminou. Tente de novo.",
  ringGone: "Essa chamada terminou antes de você poder atender.",

  // What else the question of a destructive action ends (`callImpact.ts`): the Space's call, and a
  // person's calls. The channel is `null` while this device does not know its name.
  endsCall: (channel: string | null) =>
    channel === null ? "Isto encerra sua chamada." : `Isto encerra sua chamada em ${channel}.`,
  endsCallAndStream: (channel: string | null) =>
    channel === null
      ? "Isto encerra sua chamada e para sua transmissão."
      : `Isto encerra sua chamada em ${channel} e para sua transmissão.`,
  endsCallWith: (name: string) => `Isto também encerra sua chamada com ${name}.`,
  declinesCallFrom: (name: string) => `Isto também recusa a chamada de ${name}.`,
  stopsWatching: (name: string) => `Isto também para a transmissão de ${name} que você está assistindo.`,

  // The system notification for a ring (the name is left out when message content is hidden).
  notificationTitle: (name: string) => `Chamada recebida de ${name}`,
  notificationTitleHidden: "Chamada recebida",
  notificationBody: "Abra o Yappers para atender ou recusar.",

  errorMessage: (code: string): string => commandErrorMessage("pt-BR", code, "calls.errorMessage"),
} as const;
