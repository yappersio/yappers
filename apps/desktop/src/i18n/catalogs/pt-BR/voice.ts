import { commandErrorMessage } from "../../commandErrors";
// Catalog for Space voice (plan 7.11, design-system 10.3): voice channels
// and their participants in the channel list, the voice stage (header,
// tiles, stage bar, not joined and empty), the voice session in the context
// column, the voice panel in the nav footer, the device and push-to-talk
// controls shared by the settings popover and the settings page's voice
// section, the media-error notices with what to do about each, the menu of a
// participant (volume, Mute for me) and the voice section's AI noise
// suppression and microphone test. Command refusals keep
// `scopedSpaces.errorMessage`, which covers `scoped_audio_unavailable` with
// the other closed scoped codes.

import type {
  ScopedVoiceCallNotice,
  ScopedVoiceMediaError,
} from "../../../bridge/scopedVoiceBridge";

export const voiceMessages = {
  joinWithCamera: "Entrar com a câmera",
  joinVideo: "Entrar na chamada de vídeo",
  previousCameras: "Anterior",
  nextCameras: "Próxima",
  cameraPage: (page: number, pages: number) => `${page} / ${pages}`,
  cameraFocus: (name: string) => `Ampliar a câmera de ${name}`,
  cameraUnfocus: (name: string) => `Reduzir a câmera de ${name}`,
  callPeople: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return plural.select(count) === "one" ? `${count} pessoa nesta chamada` : `${count} pessoas nesta chamada`;
  },

  // Channel list.
  joinChannel: (name: string) => `Entrar no canal de voz ${name}`,
  connectedChannel: (name: string) => `Canal de voz ${name}, conectado`,
  joiningChannel: (name: string) => `Entrando no canal de voz ${name}\u2026`,
  participantsLabel: (name: string) => `Em ${name}`,
  channelActions: (name: string) => `Ações de ${name}`,
  countIn: "em",
  joinHint: "Entrar",
  you: "Você",
  youSuffix: "(você)",
  youTag: "Você",
  speaking: "Falando",
  muted: "Silenciado",
  /** A card's state chip, where the room is one compact line. */
  mutedShort: "Microfone silenciado",
  deafened: "Ensurdecido",
  cameraOn: "Câmera ligada",
  listening: "Ouvindo",
  linkConnecting: "Conectando\u2026",
  connectionLostReconnecting: "Conexão perdida, reconectando…",
  linkReconnecting: "Reconectando\u2026",
  // A participant the local account blocked (plan slice S40): still in the channel, never played.
  blocked: "Bloqueado",
  blockedHint: "Você bloqueou essa pessoa, então não a ouve.",

  // Voice stage.
  stageMeta: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `Voz \u00b7 ${count} ${plural.select(count) === "one" ? "conectado" : "conectados"}`;
  },
  // Before this device joins, the count is who is there, never a connection of its own.
  stageMetaHere: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return plural.select(count) === "one" ? "Voz \u00b7 1 pessoa aqui" : `Voz \u00b7 ${count} pessoas aqui`;
  },
  // The call stage's tiles and cards (M6).
  screenOf: (name: string) => `Tela de ${name}`,
  watch: "Assistir",
  switchStream: "Alternar",
  ownScreen: "Você está compartilhando sua tela",
  screenPaused: "Vídeo pausado para manter a chamada fluida",
  cannotPlay: "Este dispositivo não consegue reproduzir este vídeo",
  streamerFull: "A conexão de quem transmite não aguenta mais espectadores agora. Tentando de novo…",
  shownInCallPanel: "Mostrado no painel da chamada",
  statsTitle: "Estatísticas da transmissão",
  statsReceived: (fps: number) => `Recebido: ${fps} fps`,
  statsDecoded: (fps: number) => `Decodificado: ${fps} fps`,
  statsDelay: (ms: number) => `Atraso: cerca de ${ms} ms`,
  statsDelayUnknown: "Atraso: não medido",
  statsFrozen: (count: number, seconds: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return count === 0
      ? "Congelado: nunca"
      : `Congelado: ${count} ${plural.select(count) === "one" ? "vez" : "vezes"}, ${seconds} s`;
  },
  statsPathUnknown: "Caminho: não medido",
  live: "Ao vivo",
  liveFor: (minutes: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    if (minutes === 0) return "Ao vivo há menos de um minuto";
    return plural.select(minutes) === "one" ? "Ao vivo há 1 minuto" : `Ao vivo há ${minutes} minutos`;
  },
  inCallFor: (minutes: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    if (minutes === 0) return "Na chamada há menos de um minuto";
    return plural.select(minutes) === "one" ? "Na chamada há 1 minuto" : `Na chamada há ${minutes} minutos`;
  },
  stageMetaLoading: "Voz",
  kickerVoice: "Voz",
  participantsError: "Não foi possível carregar quem está neste canal.",
  rttShort: (ms: number) => `${ms} ms`,
  pathSelf: "Este dispositivo",
  pathDirect: "Direto",
  pathDirectRtt: (ms: number) => `Direto \u00b7 ${ms} ms`,
  pathRelayed: "Via relay",
  pathRelayedRtt: (ms: number) => `Via relay \u00b7 ${ms} ms`,
  pathRelayShort: "Relay",
  viaRelay: "Via relay",
  emptyTitle: "Ninguém aqui ainda.",
  emptyDescription: "Entre para começar.",
  joinVoice: "Entrar na voz",
  callControls: "Controles da chamada",
  leaveShort: "Sair",

  // Voice session (context column).
  sessionTitle: "Sessão de voz",
  sessionPeople: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return plural.select(count) === "one" ? `${count} pessoa` : `${count} pessoas`;
  },
  linksTitle: "Conexões",
  connectedOf: (linked: number, total: number) => `${linked}/${total}`,
  connectedWord: "conectados",
  perPeerHeading: "Por pessoa",
  yourAudioHeading: "Seu áudio",
  latencyKey: "Latência",
  nodeLabel: (code: string) => `Nó ${code}`,
  connectionHeading: "Conexão",
  audioHeading: "Áudio",
  joinedAt: (time: string) => `Entrou ${time}`,


  // Voice panel.
  panelLabel: "Voz",
  connected: "Voz conectada",
  joining: "Conectando\u2026",
  connectedNoAudio: "Conectado sem áudio",
  channelInSpace: (channel: string, space: string) => `${channel} / ${space}`,
  placeSeparator: " / ",
  openStage: (place: string) => `${place}. Abrir o palco de voz`,
  pttShort: "PTT",
  pingLabel: (ms: number) => `Ida e volta mais lenta nesta chamada: ${ms} ms`,
  pingHint: "O maior atraso até alguém nesta chamada.",
  mute: "Silenciar",
  deafen: "Ensurdecer",
  settings: "Configurações de voz",
  closeSettings: "Fechar configurações de voz",
  pushToTalkHint: (key: string) => `Falar ao apertar: segure ${key}`,
  transmitting: "Transmitindo",
  retryMedia: "Tentar de novo",
  openSettings: "Abrir Configurações",
  // Large calls (P-VOICE-FORWARDERS).
  relayingFor: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return plural.select(count) === "one" ? "Retransmitindo áudio para 1 pessoa" : `Retransmitindo áudio para ${count} pessoas`;
  },
  tryAnotherRoute: "Tentar outra rota",
  callNotice: (notice: ScopedVoiceCallNotice): string => {
    switch (notice) {
      case "full":
        return "Esta chamada está cheia (75 pessoas).";
      case "full_capacity":
        return "Esta chamada não pode receber mais pessoas agora.";
      case "needs_update":
        return "Alguém aqui precisa atualizar o Yappers antes que mais pessoas entrem.";
      case "struggling":
        return "Sua conexão está instável: você ouve menos pessoas ao mesmo tempo.";
      case "reconnecting":
        return "Reconectando áudio\u2026";
      case "links_down":
        return "Reconectando\u2026";
      case "connection_lost":
        return "Chamada encerrada: conexão perdida";
    }
  },
  mediaError: (code: ScopedVoiceMediaError): string => commandErrorMessage("pt-BR", code, "voice.mediaError"),
  actionError: (code: string): string => commandErrorMessage("pt-BR", code, "voice.actionError"),

  // Devices and push-to-talk (settings popover and settings section).
  inputDevice: "Dispositivo de entrada",
  outputDevice: "Dispositivo de saída",
  cameraDevice: "Câmera",
  systemDefault: "Padrão do sistema",
  systemDefaultIs: (name: string) => `Padrão do sistema · ${name}`,
  systemDefaultNoMicrophone: "Padrão do sistema · sem microfone",
  noMicrophone: "Sem microfone",
  defaultDevice: (name: string) => `${name} (padrão)`,
  unnamedDevice: "Dispositivo sem nome",
  unavailableDevice: "Dispositivo indisponível",
  unavailableDeviceHint: "Este dispositivo não está conectado. Escolha outro.",
  devicesLoading: "Carregando dispositivos de áudio\u2026",
  devicesUnavailable: "Lista de dispositivos de áudio indisponível",
  inputMode: "Modo de entrada",
  voiceActivity: "Atividade de voz",
  pushToTalk: "Falar ao apertar",
  pushToTalkKey: "Tecla para falar ao apertar",
  pushToTalkKeyHint: "Pressione o botão e depois a tecla que você segura enquanto fala.",
  pushToTalkOff: "Escolha Falar ao apertar para usar uma tecla.",
  recordKey: "Escolher uma tecla",
  recordingKey: "Pressione uma tecla\u2026 (Esc cancela)",
  clearKey: "Limpar",
  globalShortcut: "Funciona em outros apps também",
  globalShortcutHint: "Outros apps não recebem esta tecla enquanto ela está em uso.",
  globalShortcutActive: "Funciona em todos os apps enquanto você está em um canal de voz.",
  globalShortcutFailed: (key: string) =>
    `${key} não pôde ser definida para todos os apps; funciona somente no Yappers. Escolha outra tecla.`,
  modifierCtrl: "Ctrl",
  modifierAlt: "Alt",
  modifierShift: "Shift",
  modifierMeta: "Win",
  keyName: (code: string, fallback: string): string => {
    switch (code) {
      case "Space":
        return "Espaço";
      case "Enter":
      case "NumpadEnter":
        return "Enter";
      case "Tab":
        return "Tab";
      case "Backspace":
        return "Retrocesso";
      case "CapsLock":
        return "Caps Lock";
      case "Insert":
        return "Inserir";
      case "Delete":
        return "Excluir";
      case "Home":
        return "Início";
      case "End":
        return "Fim";
      case "PageUp":
        return "Página acima";
      case "PageDown":
        return "Página abaixo";
      case "ArrowUp":
        return "Cima";
      case "ArrowDown":
        return "Baixo";
      case "ArrowLeft":
        return "Esquerda";
      case "ArrowRight":
        return "Direita";
      default:
        return fallback;
    }
  },

  // Per-person volume (test round 1, T12): the menu of a voice participant. Kept on this device
  // only; the other person is never told.
  participantActions: (name: string) => `Ações de ${name}`,
  viewProfile: "Ver perfil",
  participantVolume: "Volume",
  participantVolumeValue: (percent: number) => `${percent}%`,
  muteForMe: "Silenciar para mim",
  unmuteForMe: "Reativar para mim",
  mutedForMe: "Silenciado para você",
  volumeNotKept: "Este volume vale agora, mas não foi possível salvá-lo neste dispositivo.",
  volumeRefused: "Não foi possível mudar o volume.",

  // AI noise suppression and the microphone test (test round 1, T17 and T27), in the voice settings.
  aiNoiseSuppression: "Supressão de ruído por IA",
  aiNoiseSuppressionHint:
    "Remove teclado, ventilador e outros ruídos, neste dispositivo.",
  systemEcho: "Remover o som de outros apps",
  systemEchoHint:
    "Músicas e vídeos deste computador não saem pelo seu microfone. Um Mac pede permissão uma vez.",
  micTestTitle: "Teste do microfone",
  micTestDescription:
    "Fale para testar seu microfone. Nada aqui é enviado.",
  micLevel: "Nível de entrada",
  micTestStarting: "Iniciando o microfone…",
  micTestListening: "Ouvindo seu microfone.",
  micTestInCall: "Você está em uma chamada; o medidor mostra o microfone da chamada.",
  micTestMuted: "Você está silenciado na chamada; nada é enviado.",
  micTestFailed: "O teste do microfone não conseguiu usar seus dispositivos.",
  inputSensitivity: "Sensibilidade de entrada",
  inputSensitivityHint:
    "Sons abaixo da linha não são enviados. Desativado envia tudo.",
  sensitivityValue: (percent: number) => (percent === 0 ? "Desativado" : `${percent}%`),
  hearMyself: "Ouvir a mim mesmo",
  hearMyselfHint:
    "Ouça seu microfone como os outros vão ouvir. Use fones de ouvido para evitar eco.",
  hearMyselfInCall: "Não disponível durante uma chamada.",

  // The soundboard (design 2026-11-18 soundboard.md section 6): the call bar's panel, the
  // playing chip, the voice settings' group, Space settings > Sounds and the upload dialog.
  soundboard: {
    open: "Soundboard",
    notAllowed: "Seu cargo não pode usar o soundboard aqui.",
    packs: "Pacotes de som",
    tabSpace: "Este Space",
    tabGroup: "Este grupo",
    tabDefault: "Padrão",
    tabFavourites: "Favoritos",
    thisSpace: "este Space",
    thisGroup: "este grupo",
    sharedIn: (place: string) => `Compartilhados com todos em ${place}`,
    defaultHint: "Sons incluídos, iguais para todos",
    favouritesHint: "Seus sons marcados. Só você vê esta lista.",
    addingTo: (place: string) => `Será adicionado a ${place}. Todos lá poderão tocá-lo.`,
    addTo: (place: string) => `Adicionar um som a ${place}`,
    tabPersonal: "Meus sons",
    personalHint: "Seus próprios sons. Eles tocam em todos os Spaces e chamadas.",
    personalOff: "Este Space desativou os sons pessoais.",
    addingToPersonal: "Será adicionado a Meus sons. Você poderá tocá-lo em todos os Spaces e chamadas.",
    addToPersonal: "Adicionar um som a Meus sons",
    emptyPersonal: "Você ainda não tem sons próprios",
    emptyPersonalHint: "Adicione um e toque-o em todos os Spaces e chamadas.",
    personalUnreachable: "Não foi possível alcançar o dispositivo que tem este som",
    personalRemoveDetail: "Ele sai de Meus sons em todos os seus dispositivos.",
    personalSwitch: "Membros podem tocar os próprios sons",
    personalSwitchHint: "Os sons de Meus sons de cada membro tocam nos canais de voz deste Space. Desative para permitir apenas os sons deste Space e o pacote padrão.",
    search: "Buscar sons",
    clearSearch: "Limpar busca",
    noMatches: "Nenhum som corresponde.",
    mute: "Silenciar soundboard",
    unmute: "Reativar soundboard",
    volume: "Volume do soundboard",
    volumeValue: (percent: number) => `${percent}%`,
    manage: "Gerenciar sons",
    more: "Mais opções do soundboard",
    credits: "Créditos dos sons",
    backToSounds: "Voltar aos sons",
    creditOriginal: "Obra original, CC0",
    grid: "Sons",
    play: (name: string) => `Reproduzir ${name}`,
    preview: (name: string) => `Pré-visualizar ${name}`,
    stopPreview: (name: string) => `Parar a prévia de ${name}`,
    favourite: (name: string) => `Adicionar ${name} aos favoritos`,
    unfavourite: (name: string) => `Remover ${name} dos favoritos`,
    seconds: (value: string) => `${value} s`,
    comingSoon: "Em breve",
    notDownloaded: "Ainda não está neste dispositivo. Toque para baixar.",
    downloading: "Baixando",
    notEveryone: "Não disponível para todos nesta chamada",
    playing: "Reproduzindo",
    wait: (seconds: number) => `Aguarde ${seconds}s`,
    otherSpaceSound: "Som de outro Space",
    unknownSound: "um som",
    someone: "Alguém",
    emptySpace: "Este Space ainda não tem sons",
    emptyGroup: "Este grupo ainda não tem sons",
    emptyFavourites: "Nenhum favorito ainda",
    emptyFavouritesHint: "Marque um som com estrela para mantê-lo aqui.",
    loadFailed: "Não foi possível carregar o pacote",
    retry: "Tentar de novo",
    played: (name: string, sound: string) => `${name} reproduziu ${sound}`,
    youPlayed: (sound: string) => `Você reproduziu ${sound}`,
    mutedChip: "Silenciado",
    unmuteAction: "Reativar",
    mutedToast: "Soundboard silenciado",
    unmutedToast: "Soundboard reativado",
    peopleSounds: "Sons por pessoa",
    peerVolume: "Volume do soundboard",
    peerMute: "Silenciar os sons dessa pessoa",
    peerUnmute: "Reativar os sons dessa pessoa",
    peerVolumeOf: (name: string) => `Volume dos sons de ${name}`,
    peerMuteOf: (name: string) => `Silenciar os sons de ${name}`,
    peerUnmuteOf: (name: string) => `Reativar os sons de ${name}`,
    count: (count: number, max: number) => `${count} de ${max} sons`,
    add: "Adicionar som",
    packFull: "O pacote de sons deste Space está cheio (48). Remova um para adicionar outro.",
    edit: (name: string) => `Editar ${name}`,
    remove: (name: string) => `Remover ${name}`,
    removeTitle: (name: string) => `Remover ${name}?`,
    removeDetail: "Ele sai do pacote de sons para todos e libera o espaço.",
    removeConfirm: "Remover som",
    removed: "Som removido",
    addedBy: (name: string) => `Adicionado por ${name}`,
    kilobytes: (value: string) => `${value} KB`,
    addTitle: "Adicionar som",
    editTitle: "Editar som",
    chooseFile: "Escolher um arquivo de som",
    chooseOther: "Escolher outro arquivo",
    trim: "Parte a manter",
    trimStart: "Início",
    trimEnd: "Fim",
    selection: (seconds: string) => `Trecho de ${seconds} s`,
    name: "Nome",
    namePlaceholder: "Dê um nome ao seu som",
    nameInvalid: "Use de 1 a 32 caracteres.",
    emoji: "Emoji",
    emojiInvalid: "Use um único emoji.",
    previewUpload: "Pré-visualizar",
    stopUpload: "Parar",
    save: "Salvar",
    reading: "Lendo o arquivo",
    decoding: "Verificando o som",
    saving: "Preparando seu som",
    added: "Som adicionado",
    saved: "Som salvo",
    errorMessage: (code: string): string => commandErrorMessage("pt-BR", code),
    default: {
      airhorn: "Buzina",
      rimshot: "Rimshot",
      sadTrombone: "Trombone triste",
      crickets: "Grilos",
      recordScratch: "Arranhão de disco",
      applause: "Aplausos",
      bonk: "Bonk",
      bassDrop: "Bass drop",
      wow: "Uau",
      laughTrack: "Risadas gravadas",
      ding: "Ding",
      failBuzzer: "Buzzer de erro",
      drumroll: "Rufar de tambores",
      crowdCheer: "Torcida",
    },
  },
} as const;
