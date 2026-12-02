// The Create Space and Create channel forms (test round 1, T15 and F): what
// they add to the shared Spaces words in `scopedSpaces` -- the admission
// cards, the Space icon, the category and the private switch, and what they
// say when a step after the creation fails. Titles, name fields and the error
// sentences stay in `scopedSpaces`.

import type { DiscordMissingPart, DiscordSkipKind } from "../../../bridge/discordTemplateBridge";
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
  roomAppSetFailedTitle: "A sala foi criada, mas o Yapp dela não foi definido",
  roomAppSetFailedLine: "Abra a sala e toque em Definir app para tentar de novo.",
  roomAppInstallerOnly:
    "Só quem pode instalar apps pode escolher um Yapp aqui. Você pode criar a sala agora e definir o Yapp dela depois.",
  roomAppPickFirst: "Escolha um Yapp para criar esta sala.",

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

  // Import from a Discord template: its own dialog, opened from Create Space.
  discordImport: {
    entry: "Importar de um modelo do Discord",
    title: "Importar do Discord",
    linkLabel: "Link do modelo",
    linkHint: "Cole um link discord.new ou discord.com/template. Só a estrutura vem junto: canais, categorias e cargos.",
    linkInvalid: "Isso não é um link de modelo do Discord.",
    preview: "Prévia",
    back: "Voltar",
    create: "Criar Space",
    fetching: "Buscando o modelo no Discord…",
    building: "Montando seu Space…",
    nameLabel: "Nome do Space",
    channelsHeading: "Canais",
    rolesHeading: "Cargos",
    skippedHeading: "Não vem junto",
    noRoles: "Nenhum cargo além de Todos.",
    uncategorized: "Sem categoria",
    private: "Privado",
    readOnly: "Somente leitura",
    privacyTitle: "Contatar o Discord?",
    privacyBody: "Para ler o modelo, este dispositivo o pede ao discord.com, então o Discord vê seu endereço IP. Nada da sua conta é enviado.",
    privacyContinue: "Continuar",
    privacyCancel: "Cancelar",
    doneTitle: "Seu Space está pronto",
    doneMissing: "Algumas partes não puderam ser criadas. Você pode adicioná-las nas configurações do Space.",
    openSpace: "Abrir Space",
    skipReason: (kind: DiscordSkipKind): string => {
      switch (kind) {
        case "administrator_on_everyone":
          return "Administrador em @everyone não é levado: daria todas as permissões a cada membro.";
        case "unmapped_permissions":
          return "O Yappers não tem uma permissão equivalente.";
        case "member_overwrites":
          return "Ajustes para membros específicos apontam para pessoas do servidor do Discord.";
        case "channel_permissions":
          return "Os canais do Yappers não guardam esses ajustes de permissão.";
        case "role_restriction":
          return "Um cargo não pode ser escondido nem ficar somente leitura em um canal que todos os outros usam.";
        case "slowmode":
          return "O modo lento por canal não vem junto.";
        case "voice_user_limit":
          return "Aqui os canais de voz não têm limite de pessoas.";
        case "age_restricted":
          return "A restrição de idade não vem junto.";
        case "stage_as_voice":
          return "Canais de palco chegam como canais de voz.";
        case "unsupported_channel":
          return "O Yappers não tem um canal desse tipo.";
        case "afk_channel":
          return "O Yappers não tem canal AFK.";
        case "verification_level":
          return "O nível de verificação não vem junto. Escolha quem pode entrar nas configurações do Space.";
        case "explicit_content_filter":
          return "O filtro de conteúdo não vem junto. As configurações do Space têm um filtro de palavras.";
        case "role_icon":
          return "Ícones de cargo não vêm junto.";
        case "server_language":
          return "O idioma do servidor não vem junto.";
      }
    },
    missingPart: (part: DiscordMissingPart): string => {
      switch (part) {
        case "everyone":
          return "Permissões de todos";
        case "role":
          return "Cargo";
        case "category":
          return "Categoria";
        case "category_permissions":
          return "Permissões da categoria";
        case "channel":
          return "Canal";
        case "channel_topic":
          return "Tópico do canal";
        case "channel_placement":
          return "Categoria do canal";
        case "channel_permissions":
          return "Permissões do canal";
      }
    },
  },
} as const;
