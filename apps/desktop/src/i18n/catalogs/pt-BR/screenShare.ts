import { commandErrorMessage } from "../../commandErrors";
// Catalog for screen sharing (T13, `docs/design/screen-share.md`): the Share screen button and the
// live panel, the Go Live modal, the LIVE badge and Watch, the stream stage and its notices, every
// reason a watch or a share ended, the refusals of going live and watching, and Settings > Voice's
// "Help relay calls and streams". The questions asked before a move stops a stream keep the calls catalog
// (`calls.askStopStreamAndMove`): they belong to the one-call rules.

import type { ShareEndedReason } from "../../../features/screenShare/shareController";
import type { MediaEndedReason } from "../../../features/screenShare/watchController";
import type { ShareNotice, ViewerNotice } from "../../../bridge/screenShareBridge";

export const screenShareMessages = {
  // The Share screen button and the live section of the voice panel.
  shareScreen: "Compartilhar tela",
  panelLabel: "Compartilhamento de tela",
  qualitySummary: (resolution: string, frameRate: number) => `${resolution} · ${frameRate} fps`,
  stop: "Parar",
  stopLabel: "Parar de compartilhar sua tela",
  changeSource: "Mudar fonte",
  changeSourceLabel: "Escolher outra tela ou janela para compartilhar",
  // The app's own source picker (Windows).
  chooseScreen: "Escolher uma tela",
  chooseWindow: "Escolher uma janela",
  noScreens: "Nenhuma tela encontrada para compartilhar.",
  noWindows: "Nenhuma janela para compartilhar. Abra primeiro o app que você quer compartilhar.",
  screenNumber: (number: number) => `Tela ${number}`,
  sourceMinimized: "Restaure a janela para compartilhá-la",
  shareBusy: "Você já está compartilhando a tela.",
  sourceSize: (width: number, height: number) => `${width}×${height}`,
  shareThis: "Compartilhar",
  qualityLabel: "Qualidade da transmissão",
  qualityHint: "As mudanças valem na hora; a transmissão continua.",
  previewLabel: "Prévia do que você compartilha",
  sharing: "Compartilhando",
  showShareDetails: "Mostrar detalhes do compartilhamento",
  hideShareDetails: "Ocultar detalhes do compartilhamento",
  watchingShort: (count: number) => `${count} assistindo`,
  watchingCount: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    if (count === 0) return "Ninguém está assistindo ainda";
    return plural.select(count) === "one" ? "1 pessoa está assistindo" : `${count} pessoas estão assistindo`;
  },
  viewersLabel: "Quem está assistindo",
  viewersTitle: "Assistindo sua tela",
  viewersEmpty: "Ninguém ainda. As outras pessoas na chamada podem tocar em Assistir.",
  viewersClose: "Fechar a lista de espectadores",
  watchingInCall: "Assistindo na chamada",
  stats: "Estatísticas",
  statsClose: "Fechar as estatísticas",
  statsEmpty: "Ainda sem números; eles chegam a cada 10 segundos.",
  statsUnknown: "–",
  statsEncoding: (encoding: number) => (encoding === 0 ? "Principal" : "Baixa"),
  statsCapture: (fps: number, delivered: string, asked: string) =>
    `Captura ${fps} fps · ${delivered} (pedido ${asked})`,
  statsEncode: (fps: number, repeated: number, ms: string) =>
    `Codificação ${fps} fps (${repeated} repetidos) · ${ms} ms`,
  statsSent: (fps: number) => `Enviado ${fps} fps`,
  nativeCapture: "Captura de tela integrada",
  nativeCaptureHint:
    "Compartilha janelas e jogos com fluidez. Desative se o compartilhamento de tela falhar neste computador.",
  nativeCaptureFailed: "Não foi possível mudar a configuração. Tente de novo.",
  statsPathPage: "Captura: na página do app",
  statsPathNative: (way: "monitor" | "crop" | "window", encoder: "hardware" | "software") =>
    `Captura: integrada, ${
      way === "monitor" ? "tela inteira" : way === "crop" ? "janela recortada da tela" : "janela"
    } · codificador ${encoder === "hardware" ? "GPU" : "software"}`,
  statsBitrate: (mbit: string, bpp: string) => `Taxa de bits ${mbit} Mbit/s · ${bpp} bpp`,
  statsKeyframes: (count: number) => `Quadros-chave ${count}`,
  statsDropped: (total: number, encoder: number, pipeline: number, host: number) =>
    `Descartados ${total} (codificador ${encoder}, pipeline ${pipeline}, host ${host})`,

  // The Go Live modal.
  goLiveTitle: "Go Live",
  goLiveIn: (place: string) => `Compartilhe sua tela com todos em ${place}.`,
  goLiveWith: (name: string) => `Compartilhe sua tela com ${name}.`,
  goLiveHere: "Compartilhe sua tela com todos nesta chamada.",
  whatToShare: "O que compartilhar",
  screen: "Tela",
  screenDescription: "Tudo em um dos seus monitores",
  window: "Janela",
  windowDescription: "Só a janela de um app",
  screenOrWindow: "Tela ou janela",
  screenOrWindowDescription: "Em seguida, seu sistema pergunta qual",
  windowTipLead: "Compartilhar uma janela",
  windowTipLabel: "Compartilhar uma janela",
  windowTip:
    "Uma janela coberta ou minimizada pode atualizar devagar. Mantenha-a visível ou compartilhe a tela inteira.",
  videoDevice: "Dispositivo de vídeo",
  videoDeviceDescription: "O que uma câmera ou o OBS envia",
  videoDeviceTipLead: "Dispositivo para transmitir",
  videoDeviceTipLabel: "Sobre dispositivos de vídeo",
  videoDeviceTip: "Uma câmera ou uma câmera virtual, por exemplo, OBS Virtual Camera.",
  deviceLabel: "Dispositivo",
  deviceUnnamed: (place: number) => `Câmera ${place}`,
  noVideoDevice: "Nenhum dispositivo de vídeo encontrado",
  resolution: "Resolução",
  resolutionName: (resolution: "p360" | "p720" | "p1080" | "p1440" | "source") => {
    switch (resolution) {
      case "p360":
        return "360p";
      case "p720":
        return "720p";
      case "p1080":
        return "1080p";
      case "p1440":
        return "1440p";
      case "source":
        return "Fonte";
    }
  },
  frameRate: "Taxa de quadros",
  frameRateName: (frameRate: number) => `${frameRate} fps`,
  bestFor: "Melhor para",
  smoothMotion: "Movimento fluido",
  sharpText: "Texto nítido",
  directViewers: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return plural.select(count) === "one"
      ? "Sua conexão alimenta 1 espectador diretamente nesta qualidade."
      : `Sua conexão alimenta cerca de ${count} espectadores diretamente nesta qualidade.`;
  },
  directViewersMore: "Todos além disso assistem por outros espectadores.",
  directViewersNone:
    "Sua conexão não consegue transmitir nesta qualidade. Escolha uma mais baixa.",
  privacyMode: "Modo privado: menos espectadores",
  privacyModeHint:
    "Somente relays, então até 1080p a 30 fps.",
  onlyThisCall: "Só quem está nesta chamada pode assistir.",
  pickerNextDevice: "A transmissão começa com o dispositivo que você escolheu.",
  pickerNextSystem: "Em seguida, seu sistema pergunta qual tela ou janela compartilhar.",
  pickerNextScreen: "Em seguida, seu sistema pergunta qual tela compartilhar.",
  pickerNextWindow: "Em seguida, seu sistema pergunta qual janela compartilhar.",
  includeSound: "Incluir som",
  includeSoundHint: "Todo o áudio do computador, exceto o Yappers",
  goLive: "Go Live",
  goLiveWorking: "Aguardando sua escolha…",
  noQualityOffered: "Este dispositivo não consegue codificar vídeo para compartilhar.",
  loadingSettings: "Verificando o que este dispositivo pode compartilhar…",

  // Going live, changing the source or the quality: what went wrong.
  startFailure: (reason: "unsupported" | "capture_failed" | "backend", code: string): string => {
    if (reason === "unsupported") {
      return "Este dispositivo não consegue compartilhar nesta qualidade. Escolha uma mais baixa.";
    }
    if (reason === "capture_failed") {
      return "Não foi possível capturar sua tela. Permita a gravação de tela para o Yappers nas configurações do sistema.";
    }
    return commandErrorMessage("pt-BR", code, "screenShare.startFailure");
  },
  changeSourceFailed: "Não foi possível compartilhar a nova fonte. Sua transmissão continua com a antiga.",
  // macOS refused the capture (SS8).
  captureDenied: "Permita o Yappers em Ajustes do Sistema > Privacidade > Gravação de Tela.",
  deviceDenied: "Permita o acesso à câmera para o Yappers nas configurações do sistema.",
  deviceFailed: "Não foi possível abrir este dispositivo de vídeo. Feche outros apps que o usam ou escolha outro.",
  openSettings: "Abrir Configurações",
  soundBlocked: "Os espectadores não recebem som. Permita a gravação de áudio do sistema nos Ajustes do Sistema.",
  qualityFailed: "Essa qualidade não está disponível enquanto você transmite.",
  soundFailed: "Não foi possível mudar o som. Sua transmissão continua como estava.",

  // The sharer is told why a stream stopped (a stop by the person, or leaving the call, is not news).
  shareEnded: (reason: Exclude<ShareEndedReason, "stopped" | "call_left">): string => commandErrorMessage("pt-BR", "screen_share_ended_" + reason, "screenShare.shareEnded"),
  shareNotice: (notice: ShareNotice): string => {
    switch (notice) {
      case "capture_limited":
        return "A captura ou a codificação está lenta neste dispositivo.";
      case "viewer_skips":
        return "Um espectador relatou quadros perdidos. Qualidade reduzida.";
      case "path_pressure":
        return "A rota de vídeo está congestionada. Qualidade reduzida.";
      case "relay_pressure":
        return "A rota pelo retransmissor está congestionada. Qualidade reduzida.";
      case "relay_budget":
        return "Limite de relay: qualidade reduzida";
    }
  },

  // The LIVE badge and Watch.
  liveBadge: "Ao vivo",
  liveBadgeLabel: (name: string) => `${name} está ao vivo`,
  youAreSharing: "Você está compartilhando",
  startedSharing: (name: string) => `${name} começou a compartilhar a tela`,
  watch: "Assistir",
  watchLabel: (name: string) => `Assistir à tela de ${name}`,
  watchingNow: (name: string) => `Assistindo ${name}`,
  stopWatching: "Parar de assistir",
  stopWatchingLabel: (name: string) => `Parar de assistir à tela de ${name}`,
  openStage: "Abrir a transmissão",

  // The stream stage.
  stageMeta: (width: number, height: number, frameRate: number) =>
    `${width} × ${height} · ${frameRate} fps`,
  connecting: "Conectando à transmissão…",
  fullScreen: "Tela cheia",
  exitFullScreen: "Sair da tela cheia",
  streamVolume: "Volume da transmissão",
  streamVolumeValue: (percent: number) => `${percent} %`,
  muteStream: "Silenciar a transmissão",
  unmuteStream: "Ativar som da transmissão",
  streamVolumeFailed: "Não foi possível salvar o volume da transmissão.",
  dismissEnded: "Fechar",
  viewerNotice: (notice: ViewerNotice): string => {
    switch (notice) {
      case "reconnecting":
        return "Reconectando à transmissão…";
      case "catching_up":
        return "Conexão ruim: atualizando";
    }
  },
  watchEnded: (reason: MediaEndedReason): string => commandErrorMessage("pt-BR", "screen_watch_" + reason, "screenShare.watchEnded"),
  watchFailure: (code: string): string => commandErrorMessage("pt-BR", code, "screenShare.watchFailure"),
  streamEndedBeforeWatch: "A transmissão terminou antes de você poder assistir",

  // A DM call's camera.
  camera: "Câmera",
  cameraOn: "Ligar câmera",
  cameraOff: "Desligar câmera",
  flipCamera: "Virar câmera",
  selfCameraLabel: "Sua câmera",
  cameraDenied: "Acesso à câmera negado",
  cameraFailed: "Não foi possível iniciar a câmera",
  cameraNotAllowed: "Você não pode ativar uma câmera aqui",
  cameraBackground: "Câmera desligada em segundo plano",
  cameraFallback: "Sua câmera escolhida não está conectada. Usando a câmera padrão.",

  // Settings > Voice.
  helpRelay: "Ajudar a repassar chamadas e transmissões",
  helpRelayHint:
    "Repassa chamadas e transmissões quando você tem banda sobrando. Desativado no modo privado.",
  helpRelayFailed: "Não foi possível salvar essa configuração.",
  // Drawing on a shared screen.
  draw: "Desenhar",
  drawAsked: "Pedido…",
  drawPenOn: "Parar de desenhar",
  drawPenOff: "Desenhar de novo",
  drawRequest: (name: string) => `${name} quer desenhar na sua tela`,
  drawAllow: "Permitir",
  drawDecline: "Recusar",
  drawDeclined: "Seu pedido para desenhar foi recusado",
  drawExpired: "Ninguém respondeu ao seu pedido para desenhar",
  drawRevoked: "Você não pode mais desenhar nesta tela",
  drawStop: (name: string) => `Impedir ${name} de desenhar`,
  drawLayer: "Desenho na tela compartilhada",
  // Who may draw on or control this device's shared screen.
  permissionsTitle: "Com permissão na sua tela",
  permissionDraw: "Pode desenhar",
  permissionControl: "Pode controlar",
  permissionStop: "Parar",
  // Remote control during a screen share.
  controlRequest: "Pedir controle",
  controlAsked: "Pedido…",
  controlStop: "Parar de controlar",
  controlStopNamed: (name: string) => `Tirar o controle de ${name}`,
  controlDeclined: "Seu pedido de controle foi recusado",
  controlExpired: "Ninguém respondeu ao seu pedido de controle",
  controlRevoked: "Você não pode mais controlar esta tela",
  controlActive: (name: string) => `${name} está controlando`,
  controlYou: "Você está controlando",
  controlLayer: "Você está controlando a tela compartilhada. Aperte Escape duas vezes para parar.",
  controlKeyboard: "Teclado",
  controlGlow: "Mostrar um brilho enquanto alguém controla",
  controlGlowHint:
    "Uma borda suave marca a tela controlada. O botão Parar fica sempre visível.",
  controlRequestTitle: (name: string) =>
    `${name} quer controlar seu mouse e teclado.`,
  controlRequestBody:
    "Essa pessoa terá acesso total à sua área de trabalho na tela compartilhada e poderá abrir qualquer app ou configuração nela, mesmo com os atalhos do sistema desativados.",
  controlAllowShortcuts: "Permitir atalhos do sistema",
  controlAllowShortcutsHint:
    "Tecla Windows, Alt+Tab e atalhos do sistema parecidos. Desativado por padrão.",
  controlContact: "Nos seus contatos",
  controlNotContact: "Não está nos seus contatos",
  controlAccountCode: (code: string) => `Código da conta ${code}`,
  controlUnverified: "O controle remoto ainda não está disponível nesta plataforma.",
  controlElevated: "O Yappers está em execução como administrador. Reinicie-o normalmente para permitir o controle.",
  controlCtrlAltDel: "Não é possível enviar Ctrl+Alt+Del.",
  controlAllow: "Permitir",
  controlDecline: "Recusar",
  controlAccessibility:
    "Permita o Yappers em Privacidade e Segurança → Acessibilidade e peça de novo.",
  controlWayland: "O controle ainda não funciona no Wayland.",
  controlFailed: "Não foi possível responder a esse pedido de controle.",
  controlBlocked: (reason: "elevated" | "app_window"): string => reason === "elevated"
    ? "Uma janela de administrador não pode ser controlada"
    : "As janelas do Yappers não podem ser controladas. Afaste-as ou mude para outra janela.",
  controlEnded: (reason:
    | "released"
    | "revoked"
    | "controller_left"
    | "idle"
    | "flood"
    | "app_locked"
    | "chat_locked"
    | "screen_locked"
    | "share_ended"
    | "replaced"
    | "hotkey"
    | "hook_lost"): string => {
    switch (reason) {
      case "released": return "O controle terminou";
      case "revoked": return "Controle interrompido";
      case "controller_left": return "Quem controlava saiu";
      case "idle": return "O controle terminou após 10 minutos sem uso";
      case "flood": return "O controle terminou: comandos demais";
      case "app_locked": return "O controle terminou: o app foi bloqueado";
      case "chat_locked": return "O controle terminou: um bloqueio de conversa foi ativado";
      case "screen_locked": return "O controle terminou: a tela foi bloqueada";
      case "share_ended": return "O controle terminou com a transmissão";
      case "replaced": return "Outra pessoa assumiu o controle";
      case "hook_lost": return "Controle encerrado: os ganchos de entrada pararam de responder";
      case "hotkey": return "O controle terminou com o atalho de emergência";
    }
  },
} as const;
