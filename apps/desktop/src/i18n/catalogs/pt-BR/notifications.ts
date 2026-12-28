// Catalog of the notifications (plan slice T5): the Settings section, the Space's notification
// level (its menu in the switcher, P-PRESENCE-SCALE section 4), the channel header's bell and the wording of the system
// notifications themselves. The sounds have no words.

import type { MuteDuration } from "../../../app/notifications/muteUntil";
import type { NotificationLevel } from "../../../app/notifications/notificationLevels";

export const notificationsMessages = {
  section: "Notificações",
  title: "Notificações",
  pushLabel: "Notificações de despertar",
  pushHint: "Recebe novas mensagens enquanto o Yappers está fechado. Nenhum conteúdo de mensagem é enviado.",
  pushPrivacy: "Desativado por padrão no modo privado.",
  pushUnsupported: "Notificações de despertar indisponíveis.",
  pushEnabled: "Notificações de despertar ativadas.",
  pushDisabled: "Notificações de despertar desativadas.",
  pushFailed: "Não foi possível atualizar as notificações de despertar. Tente de novo.",
  pushPending: "Atualizando notificações de despertar…",

  mobileSystemTitle: "Notificações do sistema",
  mobileEnable: "Mostrar notificações do sistema",
  mobileChannelName: "Mensagens e solicitações de amizade",
  mobileHiddenBody: "Você tem novas atividades no Yappers.",
  mobileSilentChannelName: "Mensagens e solicitações de amizade silenciosas",
  mobileCallChannelName: "Chamadas recebidas",
  mobileTransferChannel: "Transferências de arquivos",
  mobileTransferTitle: "Transferindo arquivos",
  mobileTransferBody: (count: string): string => {
    const value = Number(count.replace(/\D/g, ""));
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(value) === "one" ? "transferência em andamento" : "transferências em andamento"}`;
  },
  backgroundConnection: "Ficar conectado em segundo plano",
  backgroundConnectionDescription: "Entrega mais rápida enquanto o Yappers está em segundo plano. Mantém uma notificação visível e usa mais bateria.",
  batteryOptimized: "O Android pode interromper o Yappers em segundo plano para economizar bateria.",
  batteryOptimizedAction: "Permitir",
  mobilePermissionLoading: "Verificando permissão de notificações do sistema…",
  mobilePermissionAllowed: "As notificações do sistema estão permitidas.",
  mobilePermissionBlocked: "As notificações do sistema estão bloqueadas. Permita-as aqui ou nas configurações do Android.",
  mobileChannelBlocked: "Um ou mais canais de notificação estão bloqueados nas configurações do Android.",
  mobilePermissionFailed: "Não foi possível ler as configurações de notificações do sistema. Tente as configurações do Android.",
  mobilePermissionRequest: "Permitir notificações",
  mobileOpenSystemSettings: "Abrir configurações do Android",
  mobileFullScreenCalls: "Permite mostrar chamadas na tela bloqueada",
  mobileFullScreenAction: "Abrir configurações",


  iosOpenSystemSettings: "Abrir Ajustes do iOS",
  iosPermissionBlocked: "As notificações do sistema estão bloqueadas. Permita-as aqui ou nos Ajustes do iOS.",
  iosPermissionFailed: "Não foi possível ler as configurações de notificação. Tente os Ajustes do iOS.",
  iosSoundLimited: "Os sons de notificação estão desativados nos Ajustes do iOS.",
  iosDeliveryScope: "Depende do iOS e das notificações de despertar.",
  iosSoundScope: "Os sons de notificação seguem os Ajustes do iOS.",
  mobileSystemUnavailable: "As notificações do sistema ainda não estão disponíveis. Os sons abaixo tocam enquanto o Yappers está aberto.",
  mobileDoNotDisturbDescription: "Silencia as notificações aqui. Sons da interface e retorno tátil continuam.",
  haptics: "Retorno tátil",

  description:
    "Notificações, sons e Não perturbe neste dispositivo.",
  desktop: "Mostrar notificações na área de trabalho",

  showContent: "Mostrar conteúdo das mensagens",
  showContentDescription:
    "Desativado: as notificações só dizem que há uma nova mensagem.",
  soundsGroup: "Sons",
  sounds: "Tocar sons de notificação",

  volume: "Volume",
  volumePercent: (percent: number): string => `${percent}%`,
  testSound: "Tocar um som de teste",
  uiSoundsGroup: "Sons da interface",
  uiSounds: "Tocar sons da interface",

  uiVolume: "Volume da interface",
  clickSounds: "Tocar sons de clique nos botões",

  doNotDisturb: "Não perturbe",
  doNotDisturbDescription:
    "Silencia todas as notificações aqui. Sons da interface e contagens de não lidas continuam.",

  spaceNotifications: "Notificações",
  notificationLevel: (level: NotificationLevel): string => {
    switch (level) {
      case "all":
        return "Todas as mensagens";
      case "mentions":
        return "Somente menções";
      case "nothing":
        return "Nada";
    }
  },
  muteChannel: "Silenciar canal",
  mute: {
    mute: "Silenciar",
    unmute: "Reativar",
    muteChannel: "Silenciar canal",
    unmuteChannel: "Reativar canal",
    muteChat: "Silenciar conversa",
    unmuteChat: "Reativar conversa",
    duration: (duration: MuteDuration): string => {
      switch (duration) {
        case "15m":
          return "15 minutos";
        case "1h":
          return "1 hora";
        case "8h":
          return "8 horas";
        case "24h":
          return "24 horas";
        case "forever":
          return "Até eu reativar";
      }
    },
    /** `remaining` is null for a mute that lasts until it is turned back on. */
    status: (remaining: { unit: "minutes" | "hours"; amount: number } | null): string =>
      remaining === null
        ? "Silenciado \u{b7} até você reativar"
        : `Silenciado \u{b7} ${remaining.amount === 1 ? "falta" : "faltam"} ${remaining.amount} ${remaining.unit === "minutes" ? "min" : "h"}`,
  },
  conversationGone: "Essa conversa não está mais disponível.",
  muteLimitReached: "Há Spaces ou canais silenciados demais. Reative um para silenciar outro.",
  toast: {
    newMessage: "Nova mensagem",
    newMention: "Nova menção",
    inviteLink: "Link de convite",
    friendCode: "Código de amigo",
    code: "Código",
    newMessages: (count: string): string => `${count} novas mensagens`,
    summaryBody: (count: string, text: string): string => `${count} novas mensagens \u{00b7} ${text}`,
    channelTitle: (spaceName: string, channelName: string): string =>
      `${spaceName} \u{203a} #${channelName}`,
    channelOnlyTitle: (channelName: string): string => `#${channelName}`,
    channelBody: (sender: string, text: string): string => `${sender}: ${text}`,
    mentionBody: (sender: string, text: string): string => `${sender} mencionou você: ${text}`,
    unknownActor: "Pessoa desconhecida",
    friendRequestTitle: "Nova solicitação de amizade",
    friendRequestBody: (name: string): string => `${name} quer ser seu amigo.`,
    friendRequestsTitle: "Novas solicitações de amizade",
    friendRequestsBody: (count: string): string => `${count} pessoas querem ser seus amigos.`,
    friendAcceptedTitle: "Solicitação de amizade aceita",
    friendAcceptedBody: (name: string): string => `${name} aceitou sua solicitação de amizade.`,
    lockedTitle: "Yappers",
    lockedBody: "Você tem novas atividades. Desbloqueie o Yappers para vê-las.",
    untitledGroup: "Conversa em grupo",
  },
} as const;
