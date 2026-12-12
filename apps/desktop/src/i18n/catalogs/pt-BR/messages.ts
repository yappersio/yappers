import { commandErrorMessage } from "../../commandErrors";
export const messagesMessages = {
  mobileNameUnavailable: "Nome indisponível",
  // Direct-message navigation.
  navLabel: "Mensagens",
  directMessages: "Mensagens diretas",
  searchPeople: "Buscar pessoas",
  goToPeople: "Ir para Pessoas",
  // Appearance inspector (design-system 10.9).
  appearanceTitle: "Aparência",
  appearanceClose: "Fechar aparência",
  appearanceDefaultsTarget: "Padrões de Mensagens",
  appearanceChatTarget: "Esta conversa",
  appearanceGroupMessages: "Mensagens",
  appearanceGroupBackground: "Fundo",
  appearanceBackgroundFill: "Preencher",
  appearanceBackgroundNone: "Nenhum",
  appearanceBackgroundAccent: "Destaque",
  appearanceManagedImage: "Sua imagem",
  appearanceIncomingBubble: "Mensagens recebidas",
  appearanceOutgoingBubble: "Suas mensagens",
  appearanceBubbleRadius: "Raio da bolha",
  appearanceNeutral: "Simples",
  appearanceSoft: "Bolha suave",
  appearanceAccent: "Bolha de destaque",
  appearanceUndo: "Desfazer",
  appearanceOpen: "Aparência da conversa",
  appearanceImportBackground: "Escolher uma imagem",
  appearanceChooseBackground: "JPEG, PNG ou WebP. Ela fica neste dispositivo.",
  appearanceImportingBackground: "Preparando imagem…",
  appearanceImportError: (
    error:
      | "unsupported-type"
      | "source-too-large"
      | "decode-failed"
      | "decode-timeout"
      | "dimensions-too-large"
      | "output-too-large"
      | "storage-failed",
  ) => {
    switch (error) {
      case "unsupported-type":
        return "Escolha uma imagem JPEG, PNG ou WebP.";
      case "source-too-large":
        return "Essa imagem é grande demais.";
      case "decode-timeout":
        return "Essa imagem levou tempo demais para abrir.";
      case "dimensions-too-large":
        return "Essa imagem tem pixels demais de largura ou altura.";
      case "output-too-large":
        return "Essa imagem continua grande demais depois de otimizada.";
      case "storage-failed":
        return "Não foi possível armazenar a imagem neste dispositivo.";
      case "decode-failed":
        return "Não foi possível abrir essa imagem.";
    }
  },
  appearanceImageFit: "Ajuste da imagem",
  appearanceImageCover: "Preencher",
  appearanceImageContain: "Ajustar",
  appearanceImagePositionX: "Posição horizontal",
  appearanceImagePositionY: "Posição vertical",
  appearanceImageDim: "Escurecer",
  appearanceImageBlur: "Desfoque",
  appearanceImageTint: "Tonalidade",
  appearanceImageTintNone: "Nenhuma",
  appearanceImageTintDark: "Escura",
  appearanceImageTintLight: "Clara",
  appearanceBackgroundUnavailable:
    "Esta imagem de fundo está faltando ou não pode ser lida.",
  appearanceRemoveBackground: "Remover fundo",
  pixels: (value: string) => `${value} px`,

  // The classic view.
  choosePerson: "Escolha alguém para conversar",
  openConversationShort: "Abrir conversa",
  noAcceptedPeopleTitle: "Nenhum amigo ainda",
  noAcceptedPeople:
    "Quando você fizer amizade com alguém, mande mensagem aqui.",
  conversationWith: (name: string) => `Conversa com ${name}`,
  conversationActions: (name: string) => `Conversa com ${name}: mais ações`,
  openProfile: (name: string) => `Perfil de ${name}`,
  conversationStartDivider: "Início da conversa neste dispositivo",
  conversationStartEmpty:
    "Diga olá.",

  // Timeline.
  timelineLabel: (name: string) => `Mensagens com ${name}`,
  loadingHistory: "Carregando conversa…",
  loadingOlder: "Carregando mensagens mais antigas…",
  retryOlder: "Tentar de novo",
  olderFailed: (code: string) =>
    commandErrorMessage("pt-BR", code, "messages.olderFailed"),
  historyFailedTitle: "Não foi possível carregar esta conversa",
  historyFailed: (code: string) =>
    commandErrorMessage("pt-BR", code, "messages.historyFailed"),
  historyRefreshFailed: (code: string) =>
    commandErrorMessage("pt-BR", code, "messages.historyRefreshFailed"),
  retryHistory: "Tentar de novo",
  historySyncing: (percent: string) => `Sincronizando o histórico dos seus outros dispositivos… ${percent}`,
  today: "Hoje",
  yesterday: "Ontem",
  newMessagesDivider: "Novas mensagens",
  needsNewerVersion: "Atualize o Yappers para ver esta mensagem",
  unreadableMessage: "Não é possível ler esta mensagem",
  jumpToNew: (count: number) => {
    if (count === 0) return "Ir para a mais recente";
    const plural = new Intl.PluralRules("pt-BR");
    return plural.select(count) === "one" ? "1 nova mensagem" : `${count} novas mensagens`;
  },
  newMessageAnnouncement: (name: string, text: string) => `${name}: ${text}`,
  authorYou: "Você",
  messageActions: "Ações da mensagem",
  copyText: "Copiar texto",
  copied: "Copiado",
  copyFailed: "Não foi possível copiar para a área de transferência.",
  // Edit and delete of the reader's own DMs (P-MULTI-DEVICE-DM, D4).
  editMessage: "Editar mensagem",
  deleteMessage: "Excluir mensagem",
  editedMarker: "(editada)",
  saveEdit: "Salvar",
  cancelEdit: "Cancelar",
  editFailed: "Não foi possível salvar a edição",
  deleteMessageTitle: "Excluir esta mensagem?",
  deleteMessageDetail:
    "Ela é removida para todos. Um app modificado poderia manter uma cópia.",
  changeError: (code: string) => commandErrorMessage("pt-BR", code, "messages.changeError"),

  reactionFailed: "Não foi possível mudar a reação",
  pinMessage: "Fixar mensagem",
  unpinMessage: "Desafixar mensagem",
  pinnedMarker: "Fixada",
  pinnedOpen: "Mensagens fixadas",
  pinnedClose: "Fechar mensagens fixadas",
  pinnedEmpty: "Nenhuma mensagem fixada nesta conversa ainda.",
  pinnedLoading: "Carregando mensagens fixadas…",
  pinnedErrorTitle: "Não foi possível carregar as fixadas",
  pinnedMore: "Mostrar mais",
  pinTimeline: (name: string) => `${name} fixou uma mensagem`,
  pinFailed: "Não foi possível fixar a mensagem",
  unpinFailed: "Não foi possível desafixar a mensagem",
  reactionError: (code: string) => commandErrorMessage("pt-BR", code, "messages.reactionError"),

  // Composer.
  pokes: {
    action: "Cutucar",
    menu: (name: string) => `Ações de cutucada para ${name}`,
    mute: "Não aceitar cutucadas desta pessoa",
    unmute: "Aceitar cutucadas desta pessoa",
    received: (name: string) => `👋 ${name} te cutucou`,
    peerOff: (name: string) => `${name} não aceita cutucadas`,
    unreachable: "Não foi possível acessar o dispositivo para enviar o toque.",
    offline: "Não está online",
    muted: (name: string) => `Você não aceita cutucadas de ${name}`,
    wait: (seconds: number) => `Aguarde ${seconds} s`,
    unavailable: "Cutucar não está disponível aqui",
    selfOff: "Ative “Receber cutucadas” para cutucar amigos que também ativaram.",
  },

  composerPlaceholder: (name: string) => `Mensagem para ${name}`,
  mobileComposerPlaceholder: "Mensagem…",
  composerLabel: (name: string) => `Mensagem para ${name}`,
  byteCount: (count: string, limit: string) => `${count} / ${limit}`,
  draftTooLarge: "Esta mensagem é longa demais. Encurte para enviar.",
  send: "Enviar",
  sending: "Enviando…",
  sent: "Enviada",
  retrySend: "Enviar de novo",
  resendNeedsFiles: "Enviar de novo (escolha os arquivos de novo para reenviá-los)",
  discardMessage: "Descartar",
  sendFailed: (code: string) => commandErrorMessage("pt-BR", code, "messages.sendFailed"),

  // Mailbox custody and authenticated device receipts.
  deliveryTickLabel: (
    label:
      | "waiting"
      | "sending"
      | "notSent"
      | "sent"
      | "delivered"
      | "read"
      | "notDelivered"
      | "unknown",
  ) => {
    switch (label) {
      case "waiting":
        return "Aguardando envio";
      case "sending":
        return "Enviando";
      case "notSent":
        return "Não enviada";
      case "sent":
        return "Enviada";
      case "delivered":
        return "Entregue";
      case "read":
        return "Lida";
      case "notDelivered":
        return "Não entregue";
      case "unknown":
        return "Entrega desconhecida";
    }
  },
  deliveryTickDescription: (
    label:
      | "waiting"
      | "sending"
      | "notSent"
      | "sent"
      | "delivered"
      | "read"
      | "notDelivered"
      | "unknown",
  ) => {
    switch (label) {
      case "waiting":
        return "Sai depois das mensagens anteriores.";
      case "sending":
        return "Enviando sua mensagem.";
      case "notSent":
        return "Ela não foi salva. Tente de novo ou descarte.";
      case "sent":
        return "Enviada da sua conta; sem recibo neste dispositivo.";
      case "delivered":
        return "Um dispositivo da pessoa confirmou que chegou.";
      case "read":
        return "A outra pessoa leu esta mensagem.";
      case "notDelivered":
        return "A entrega parou. A mensagem fica neste dispositivo.";
      case "unknown":
        return "Não foi possível atualizar totalmente o estado da entrega.";
    }
  },
  // #33: the read of the conversation's message history failed, not delivery.
  deliveryRefreshFailed: (time: string) => `Não foi possível carregar os detalhes da mensagem · tentado ${time}`,
  deliveryRefreshRetrying: "Carregando detalhes da mensagem…",
  retryDeliveryFacts: "Tentar de novo",
  retryDelivery: "Tentar entregar de novo",
  retryRequested: "Nova tentativa solicitada.",
  retryFailedTitle: "A nova tentativa não começou",
  cancelDelivery: "Cancelar entrega",
  cancelDeliveryTitle: "Cancelar esta entrega?",
  cancelDeliveryDetail: (name: string) =>
    `Para de tentar alcançar ${name}. A mensagem fica aqui.`,
  keepDelivery: "Continuar tentando",
  cancelRequested: "Envio cancelado.",
  cancelNothingTitle: "Nada para cancelar",
  cancelNothingDetail: "Esta entrega já tinha terminado.",
  cancelNoLongerNeeded: "Esta entrega já terminou; nada para cancelar.",
  cancelFailedTitle: "O cancelamento não funcionou",
  diagnosticCode: (code: string) => `Código de diagnóstico: ${code}`,

  // Conversation profile (design-system 10.9).
  profileEyebrow: "Perfil",
  profileAdvanced: "Avançado",
  profileUnavailable: "Perfil indisponível",
  profileUnavailableDetail:
    "Vocês não são mais amigos, então o perfil dessa pessoa fica oculto.",
  profileAbout: "Sobre",
  profileGroupTrust: "Confiança",
  profileGroupHistory: "Histórico",
  profileGroupFriendship: "Amizade",
  localControls: "Neste dispositivo",
  localControlsDetail:
    "Cada um dos seus dispositivos mantém o próprio histórico.",
  clearThisDeviceEllipsis: "Limpar neste dispositivo…",
  clearThisDeviceTitle: "Limpar a cópia deste dispositivo?",
  clearThisDeviceDetail: (name: string) =>
    `Sua conversa com ${name} é removida deste dispositivo. Isso não pode ser desfeito.`,
  clearThisDeviceBoundary:
    "A cópia dessa pessoa e seus outros dispositivos mantêm a conversa.",
  clearConfirmWord: "limpar",
  clearConfirmPrompt: (word: string) => `Digite "${word}" para confirmar`,
  confirmClearThisDevice: "Limpar do dispositivo",
  blockEllipsis: "Bloquear…",
  blockPerson: "Bloquear",
  blockTitle: (name: string) => `Bloquear ${name}?`,
  blockDetail:
    "A pessoa não pode enviar mensagens nem ver mudanças no perfil. Desbloqueie a qualquer momento em Pessoas.",
  // #37: a message's info (when it was sent and when this device received it), and this device's clock.
  messageInfo: "Informações da mensagem",
  messageSentAt: "Enviada",
  messageReceivedAt: "Recebida",
  messageSource: "Origem",
  messageInfoClockNote: "Enviada é o horário do autor; Recebida é o deste dispositivo.",
  clockOff: (amount: string, behind: boolean) => (behind ? `O relógio deste dispositivo está ~${amount} atrasado` : `O relógio deste dispositivo está ~${amount} adiantado`),
  clockOffDetail: "As mensagens usam o horário do servidor enquanto isso, então a ordem continua certa.",
  clockOffUncorrected: (amount: string) => `As mensagens carregam o horário deste dispositivo, ~${amount} de diferença. Acerte o relógio.`,
  clockAmount: (unit: "second" | "minute" | "hour", value: number) =>
    unit === "second" ? `${value} s` : unit === "minute" ? `${value} min` : `${value} h`,
  clockHowToFix: "Como corrigir",
  clockOpenSettings: "Abrir configurações de data e hora",
  clockFixTitle: "Acerte o relógio deste dispositivo",
  clockFixLead: "Ative data e hora automáticas:",
  clockFixSteps: {
    windows: "Configurações > Hora e idioma > Data e hora: ative Definir hora automaticamente e clique em Sincronizar agora.",
    macos: "Ajustes do Sistema > Geral > Data e Hora: ative Definir data e hora automaticamente.",
    linux: "Em um terminal, execute timedatectl set-ntp true.",
    android: "Configurações > Sistema > Data e hora: ative Definir hora automaticamente.",
    ios: "Ajustes > Geral > Data e Hora: ative Ajustar Automaticamente.",
  },
  // #182: request a friend's copy of this chat after a restore.
  historyShare: {
    drawerRow: "Solicitar histórico",
    tipLabel: "Sobre solicitar histórico",
    tip: (name: string) =>
      `Faltam conversas neste dispositivo? Peça a cópia de ${name}. A pessoa aceita uma vez, e as mensagens que você escolheu aparecem aqui. Fotos e arquivos carregam quando você os abre.`,
    rangeLegend: "Até onde voltar",
    range7: "Últimos 7 dias",
    range30: "Últimos 30 dias",
    range90: "Últimos 90 dias",
    rangeAll: "Tudo",
    rangeDays: (days: number) => days === 1 ? "Último dia" : `Últimos ${days} dias`,
    chooseLine: (name: string) => `${name} aprova uma vez no dispositivo dessa pessoa.`,
    ask: (name: string) => `Pedir a ${name}`,
    waiting: (name: string) => `Aguardando ${name}`,
    getting: (done: number, total: number | null) => {
      const plural = new Intl.PluralRules("pt-BR");
      const doneText = plural.select(done) === "one" ? `${done} mensagem` : `${done} mensagens`;
      if (total === null) return `${doneText} até agora`;
      return `${done} de cerca de ${total} mensagens`;
    },
    done: "Histórico adicionado",
    doneButton: "Concluir",
    ended: "Algumas mensagens não chegaram",
    noAnswer: "Ainda sem resposta",
    askAgain: "Pedir de novo",
    stop: "Parar",
    stateAsked: "Pedido feito",
    stateGetting: "Recebendo mensagens",
    stateAdded: "Adicionado",
    restoreHint: "As mensagens mais antigas não estão neste dispositivo",
    restoreAction: "Solicitar histórico",
    dismiss: "Dispensar",
    messageInfo: (name: string) => `Da cópia de ${name}`,
    restoredMarker: (name: string) => `(restaurada da cópia de ${name})`,
    restoredTip: (name: string) => `Esta mensagem voltou da cópia de ${name} após uma restauração. As edições que você fez depois podem estar faltando.`,
    bellRow: (name: string, range: string) => `${name} pede seu histórico de conversa · ${range}`,
    deviceLine: (time: string) => `Pedido de um dispositivo adicionado há ${time}`,
    cardSend: "Enviar",
    cardDecline: "Recusar",
    confirmTitle: "Enviar seu histórico de conversa?",
    confirmText: (name: string, range: string) =>
      `${name} recebe sua cópia desta conversa (${range}). Aceite só se tiver certeza de que é realmente a pessoa.`,
    confirmSend: "Enviar",
    sending: "Enviando histórico",
    sent: "Histórico enviado",
    securityBell: (name: string, device: string) =>
      `O histórico de conversa com ${name} foi pedido em ${device}`,
  },
  controlFailed: (code: string) =>
    commandErrorMessage("pt-BR", code, "messages.controlFailed"),
} as const;
