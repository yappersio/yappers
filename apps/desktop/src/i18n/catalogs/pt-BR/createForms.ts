// The Create Space and Create channel forms (test round 1, T15 and F): what
// they add to the shared Spaces words in `scopedSpaces` -- the admission
// cards, the Space icon, the category and the private switch, and what they
// say when a step after the creation fails. Titles, name fields and the error
// sentences stay in `scopedSpaces`.

import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";

export const createFormsMessages = {
  nameTooLong: "Esse nome é longo demais.",
  tryAgain: "Tentar de novo",
  skip: "Pular",

  // Create Space: who can join, chosen at creation.
  admissionLegend: "Quem pode entrar",
  admissionLabel: (policy: ScopedJoinPolicy): string => {
    switch (policy) {
      case "invite_only":
        return "Somente por convite";
      case "approval":
        return "Aprovação";
      case "open":
        return "Aberto";
    }
  },
  admissionDescription: (policy: ScopedJoinPolicy): string => {
    switch (policy) {
      case "invite_only":
        return "Só entra quem tem um convite.";
      case "approval":
        return "Os membros aprovam as solicitações de entrada.";
      case "open":
        return "Qualquer pessoa com o link pode entrar.";
    }
  },
  admissionSaveFailed: (reason: string) =>
    `Esta escolha não foi salva. ${reason} Tente de novo ou mude nas configurações do Space.`,

  // Create Space: the optional icon.
  iconLabel: "Ícone do Space",
  iconHint: "PNG ou JPEG, até 512 KB. Todos no Space veem.",
  iconChoose: "Escolher imagem",
  iconChange: "Mudar imagem",
  iconRemove: "Remover imagem",
  iconSaveFailed: (reason: string) =>
    `O ícone não foi salvo. ${reason} Tente de novo ou defina-o nas configurações do Space.`,

  // A new Space's first channels, when they could not be made.
  defaultChannelsFailedTitle: "Os primeiros canais estão faltando",
  defaultChannelsFailed: (reason: string) => `${reason} Adicione canais pela lista de canais.`,

  // Create channel: the category and the private switch.
  categoryLabel: "Categoria",
  categoryNone: "Sem categoria",
  categoryNotSyncedNote: "Este canal não vai receber as permissões da categoria até alguém que gerencia canais aplicá-las.",
  channelNotSyncedToast: "O canal foi criado, mas não recebeu as permissões da categoria; quem gerencia canais pode aplicá-las.",
  categorySaveFailed: (reason: string) =>
    `Criado, mas não movido para esta categoria. ${reason} Mova-o pela lista.`,
  privateDescription:
    "Só membros e cargos que você escolher podem ler e escrever. O proprietário e os administradores sempre podem.",

  // Create channel: the optional Channel settings section and the settings it saves after creation.
  channelSettingsTitle: "Configurações do canal",
  channelSettingsHint: "Opcional. Você pode mudar depois.",
  optional: "Opcional",
  topicSaveFailed: (reason: string) =>
    `O canal foi criado, mas o tópico não foi salvo. ${reason} Defina-o nas configurações do canal.`,
  slowModeSaveFailed: (reason: string) =>
    `O canal foi criado, mas o modo lento não foi salvo. ${reason} Defina-o nas configurações do canal.`,

  // Create channel: the type cards, the announcement's writers and the channel icon.
  channelKindLabel: (kind: "text" | "voice" | "announcement" | "app" | "forum"): string => {
    switch (kind) {
      case "text":
        return "Canal de texto";
      case "voice":
        return "Canal de voz";
      case "announcement":
        return "Canal de anúncios";
      case "app":
        return "Sala de app";
      case "forum":
        return "Fórum";
    }
  },
  channelKindDescription: (kind: "text" | "voice" | "announcement" | "app" | "forum"): string => {
    switch (kind) {
      case "text":
        return "Mensagens e arquivos";
      case "voice":
        return "Converse ao vivo";
      case "announcement":
        return "Todos leem, pessoas escolhidas escrevem";
      case "app":
        return "Um Yapp para todos aqui";
      case "forum":
        return "Publicações para conversar";
    }
  },
  writersLegend: "Quem pode escrever",
  writersDescription:
    "Todos leem. Você, o proprietário e os administradores sempre podem escrever; adicione mais abaixo.",
  channelIconLabel: "Ícone",
  channelIconNone: "Sem ícone",
  channelIconChoose: "Escolher ícone",
  channelIconChange: "Mudar ícone",
  channelIconRemove: "Remover ícone",
  channelIconMissing: "Este ícone não existe mais. Escolha outro ou remova.",
  channelIconSaving: "Salvando o ícone…",
  channelIconSaveFailed: (reason: string) => `O ícone não foi salvo. ${reason}`,
} as const;
