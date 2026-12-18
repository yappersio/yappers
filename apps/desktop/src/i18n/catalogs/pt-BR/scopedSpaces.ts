import { commandErrorMessage } from "../../commandErrors";
// Catalog for the scoped-protocol (ADR 0055) Space surface (plan slices
// S7b2b-d): the Space rail, channel sidebar, channel view, timeline,
// composer and their create dialogs, plus members/invites, join policy and
// requests, the Space avatar, categories/channel ordering, per-channel
// search and message attachments, (plan slice S36a) kick, ban, unban and
// leave, (plan slice S36b) roles and the Admin class, and (plan slice S36c)
// private, read-only and announcement channels and a channel's access
// list. It replaced the
// legacy room-protocol `spaces.ts` catalog at the S7b2e cutover.
//
// `errorMessage` covers every `ScopedErrorCode` (`bridge/scopedValidation.ts`)
// plus a closed set of purely local client-side validation codes no backend
// command ever returns (`scoped_avatar_*`, synthesized by
// `ScopedSpaceAvatarEditor.tsx` before it ever calls the bridge) -- not typed
// against that narrower union so both families share one switch instead of
// two error-rendering paths. S7b2d adds the legacy picker/selection codes
// `pickSpaceAttachments`/`discardSpaceAttachmentSelection`/
// `removeSpaceAttachmentSelectionFile` (reused as-is for the scoped
// composer, see `ScopedComposer.tsx`'s own doc) can return -- every code
// `state/attachment_selections.rs`'s own `map_attachment_selection_error` and
// `pick_space_attachments`'s/`discard_space_attachment_selection`'s/
// `remove_space_attachment_selection_file`'s own direct arms in
// `commands.rs` produce -- plus `space_authority_unavailable`,
// `state_unavailable`, `backend_unavailable` and `device_unlock_failed`,
// each independently reachable from those same calls or from the new
// `scoped_send_attachments`/`scoped_fetch_attachment`/
// `scoped_export_attachment` commands (see `scopedAttachmentsBridge.ts`'s
// own doc for why the latter three also surface the broader legacy codes,
// not only the closed `ScopedErrorCode` set). The device-unlock guard every
// scoped command runs can also return the `platform_vault_*` codes, which
// keep the shared actionable copy from `feedback.ts`.

import type { ScopedPermission } from "../../../bridge/scopedValidation";
import type { Remaining } from "../../../features/scopedSpaces/inviteShare";




export const scopedSpacesMessages = {
  relays: {
    title: "Servidores de relay do Space",
    priority: "Suas próprias configurações de conexão têm prioridade.",
    change: "Mudar", view: "Ver",
    server: (position: number) => `Servidor ${position}`,
    connected: "Conectado",
    connecting: "Conectando",
    unreachable: "Inacessível",
    latency: (milliseconds: number) => `${milliseconds} ms`,
    saved: "Servidores de relay do Space atualizados.",
    none: "Nenhum relay definido para este Space.",
    invalid: "Digite até três endereços HTTPS de servidores diferentes, sem caminho.",
    clearTitle: "Limpar os relays do Space?",
    clearDescription: "Somente as preferências de servidor deste Space serão limpas.",
    // R7-4: a device-local switch; privacy mode uses a Space's own relays only once it is on.
    trust: "Confiar no relay deste Space",
    trustHint: "Pode deixar este Space mais rápido. Ele funciona sem isso também.",
    trustChanged: "O relay deste Space mudou. Confiar de novo?",
    trustFailed: "Sua escolha não foi salva. Tente de novo.",
  },
  railTitle: "Spaces",
  railLoading: "Carregando Spaces…",
  railEmptyTitle: "Nenhum Space ainda",
  railEmptyDescription:
    "Crie um Space para começar a conversar com as pessoas que você convidar.",
  railErrorTitle: "Spaces indisponíveis",
  ownerBadge: "Proprietário",

  dashboardTitle: "Seus Spaces",
  dashboardSort: "Ordenar Spaces",
  dashboardSortActivity: "Atividade mais recente",
  dashboardSortName: "Nome",
  dashboardSortUnread: "Não lidas primeiro",
  dashboardSortDock: "Ordem do dock",
  dashboardNavSpaces: "Spaces por atividade mais recente",
  dashboardUnreadTitle: "Não lidas e menções",
  dashboardVoiceTitle: "Voz ao vivo",
  dashboardRecentTitle: "Canais recentes",
  dashboardChannelsEmpty: "Nenhum canal de texto disponível.",
  dashboardNoUnread: "Você está em dia.",
  dashboardNoVoice: "Nenhum canal de voz ao vivo.",
  dashboardLoading: "Carregando atividade dos Spaces\u2026",
  dashboardRefreshFailed: "Não foi possível atualizar a atividade dos Spaces.",
  directoryOverflowTitle: "Diretório de Spaces cheio",
  directoryOverflow: (count: number) =>
    `${count === 1 ? "1 Space não aparece" : `${count} Spaces não aparecem`} porque o diretório de Spaces da conta está cheio. Saia de um Space para abrir espaço.`,
  dashboardUnknown: "Ainda não disponível",
  dashboardOnlineUnknown: "Contagem de on-line indisponível",
  dashboardNoActivity: "Atividade recente indisponível",
  dashboardActivity: (when: string) => `Última atividade ${when}`,
  dashboardMembers: (count:number,formatted:string) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${formatted} ${plural.select(count) === "one" ? "membro" : "membros"}`;
  },
  dashboardOnline: (count: string) => `${count} on-line`,
  dashboardMentions: (count:number,formatted:string) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${formatted} ${plural.select(count) === "one" ? "menção" : "menções"}`;
  },
  dashboardMentionsAtLeast: (count:number,formatted:string) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `Pelo menos ${formatted} ${plural.select(count) === "one" ? "menção" : "menções"}`;
  },
  dashboardMentionsPartial: "Algumas menções podem estar faltando.",
  dashboardChannelInSpace: (channel: string, space: string) => `${channel} em ${space}`,
  dashboardVoicePeople:(count:number,formatted:string)=> {
    const plural = new Intl.PluralRules("pt-BR");
    return `${formatted} ${plural.select(count) === "one" ? "pessoa" : "pessoas"}`;
  },
  dashboardVoiceEmpty:"Ninguém aqui",
  dashboardPeopleMore: (count: string) => `+${count}`,
  dashboardChannelsMore: (count: string) => {
    const value = Number(count.replace(/\D/g, ""));
    const plural = new Intl.PluralRules("pt-BR");
    return `+${count} ${plural.select(value) === "one" ? "canal" : "canais"}`;
  },
  dashboardVoiceMore: (count: string) => {
    const value = Number(count.replace(/\D/g, ""));
    const plural = new Intl.PluralRules("pt-BR");
    return `+${count} ${plural.select(value) === "one" ? "sala de voz" : "salas de voz"}`;
  },

  createSpace: "Criar Space",
  createSpaceDialogTitle: "Criar um Space",
  spaceNameLabel: "Nome do Space",
  spaceNameRequired: "Digite um nome para o Space.",

  sidebarLoading: "Carregando canais…",
  sidebarErrorTitle: "Canais indisponíveis",
  sidebarEmpty: "Crie um canal de texto ou de voz para começar.",
  uncategorisedChannels: "Canais",
  selectChannelPrompt: "Selecione um canal para ver as mensagens.",

  createChannel: "Criar canal",
  createChannelDialogTitle: "Criar um canal",
  channelNameLabel: "Nome do canal",
  channelNameRequired: "Digite um nome para o canal.",

  create: "Criar",
  creating: "Criando…",
  cancel: "Cancelar",
  retry: "Tentar de novo",

  invalidLinkTitle: "Esse link não é válido.",
  invalidLinkDescription:
    "Este Space ou canal não está neste dispositivo.",
  backToSpaces: "Voltar aos Spaces",

  timelineLoading: "Carregando mensagens…",
  timelineErrorTitle: "Mensagens indisponíveis",
  catchingUpLine: "Obtendo este canal dos membros do Space.",
  timelineLabel: (channelName: string) => `Mensagens em ${channelName}`,
  loadOlder: "Carregar mensagens mais antigas",
  loadingOlder: "Carregando mensagens mais antigas…",
  loadingNewer: "Carregando mensagens mais novas…",

  editedMarker: "(editada)",
  arrivedAfterRemoval: "chegou após a remoção",
  // The Space double tick (plan slice M07e2, owner decision 57): never a
  // claim that the message was read.
  messageSent: "Enviada",
  messageDelivered: "Entregue",
  deletedMessage: "Mensagem excluída",
  keyPendingMessage: "Aguardando o desbloqueio desta mensagem…",
  // #168: the (?) on the first message of a run of locked messages.
  keyPendingTipLabel: "Sobre mensagens bloqueadas",
  keyPendingTipNote:
    "Obtendo a chave desta mensagem com outros membros. Pode levar alguns minutos; ela abre sozinha.",
  contentPendingMessage: "O conteúdo da mensagem ainda está baixando…",
  malformedMessage: "Não foi possível exibir esta mensagem.",
  emptyMessageContent: "(sem conteúdo)",

  // Received attachments (S7b2d, brief item 3).
  attachmentSave: "Salvar…",
  attachmentSaving: "Salvando…",
  attachmentSaved: (destination: string) => `Salvo em ${destination}`,
  attachmentDownload: "Baixar",
  attachmentPending: "Aguardando…",
  attachmentUnavailable: "Indisponível",
  attachmentWaitingHolder: "Aguardando alguém com este arquivo ficar on-line",
  attachmentPaused: (received: string, total: string) => `Pausado, ${received} de ${total}`,
  attachmentRetrying: (received: string, total: string) => `Tentando de novo, ${received} de ${total}`,
  attachmentRetryingShort: "Tentando de novo",
  attachmentRetry: "Tentar de novo",
  attachmentWaitSenderOffline: "O remetente está offline. Baixa quando ele voltar",
  attachmentWaitNetworkOffline: "Você está offline. Continua quando voltar a ficar online",
  attachmentWaitNoHolder: "Não foi possível alcançar ninguém com este arquivo. Tenta de novo sozinho",
  attachmentRetryStillWaiting: "Ainda não há de quem baixar. Continua tentando sozinho",
  attachmentRetryNothing: "Nada para tentar de novo: este download não está mais em espera",
  attachmentCancelWait: "Cancelar download",
  attachmentHeld: "Em espera",
  attachmentNewcomerHeld: "Arquivos como este de novos membros ficam retidos por um tempo",

  editMessage: "Editar mensagem",
  deleteMessage: "Excluir mensagem",
  saveEdit: "Salvar",
  cancelEdit: "Cancelar edição",
  deleting: "Excluindo…",

  composerPlaceholder: (channelName: string) => `Mensagem #${channelName}`,
  send: "Enviar",
  sending: "Enviando…",

  // Composer attachments (S7b2d, brief item 2).
  attachFiles: "Anexar arquivos",

  unreadCount: (display: string) => `${display} não lidas`,

  // Per-channel message search (S7b2d, brief item 1).
  searchOpen: "Buscar mensagens",
  searchClose: "Fechar busca",
  searchQueryPlaceholder: (channelName: string) => `Buscar em #${channelName}`,
  searching: "Buscando…",
  searchPrompt: "Busque nas mensagens deste canal.",
  searchResultsEmpty: (query: string) => `Nenhuma mensagem corresponde a “${query}”.`,
  searchResultsErrorTitle: "Busca indisponível",
  searchResultsLabel: (channelName: string) => `Resultados da busca em ${channelName}`,
  searchMore: "Mais resultados",
  searchPrevious: "Resultados mais recentes",
  searchLoadingMore: "Carregando mais resultados…",
  searchQueryRejectionMessage: (
    reason: "empty" | "too_long" | "control_characters",
  ): string => {
    switch (reason) {
      case "empty":
        return "Digite um termo de busca.";
      case "too_long":
        return "Essa busca é longa demais.";
      case "control_characters":
        return "Remova caracteres especiais da busca.";
    }
  },

  // Members and invites (S7b2c, brief items 1-2).
  members: "Membros",
  memberPanelTitle: "Membros",
  memberPanelLoading: "Carregando membros…",
  memberPanelErrorTitle: "Membros indisponíveis",
  memberPanelEmpty: "Nenhum membro ainda.",
  closePanel: "Fechar painel",

  // Kick, ban, unban and leave (S36a).
  memberActions: (name: string) => `Ações de membro para ${name}`,
  removeMember: "Remover do Space",
  removeMemberTitle: (name: string) => `Remover ${name} deste Space?`,
  removeMemberDetail:
    "A pessoa perde o acesso aos canais deste Space. Um novo convite permite que entre de novo.",
  banMember: "Banir",
  banMemberTitle: (name: string) => `Banir ${name}?`,
  banMemberDetail:
    "A pessoa perde o acesso e não pode voltar até ser desbanida.",
  leaveSpace: "Sair do Space",
  leaveSpaceTitle: "Sair deste Space?",
  leaveSpaceDetail: "Você perde o acesso aos canais. Só um novo convite permite entrar de novo.",
  leaveSpaceGone: "Você não está mais neste Space.",
  memberGone: (name: string) => `${name} não está mais neste Space.`,
  bannedHeading: "Banidos",
  unbanMember: "Desbanir",
  unbanMemberLabel: (name: string) => `Desbanir ${name}`,
  // The banned page of Space settings > Moderation (0.0.1 test #93).
  bansSearchLabel: "Encontrar uma pessoa banida",
  bansSearchPlaceholder: "Buscar por nome",
  bansUnknownPerson: "Nome indisponível",
  bansEmpty: "Ninguém está banido.",
  bansNoMatch: "Nenhuma pessoa banida tem esse nome.",
  bansLoading: "Carregando pessoas banidas",
  bansMeta: (date: string | null, by: string | null): string =>
    date !== null && by !== null ? `Banido ${date} por ${by}` : date !== null ? `Banido ${date}` : by !== null ? `Banido por ${by}` : "Banido",
  unbanTitle: (name: string) => `Desbanir ${name}?`,
  unbanDetail: "A pessoa pode entrar no Space de novo com um novo convite.",
  unbanned: (name: string) => `${name} foi desbanido.`,
  spaceDepartedNotice: (name: string) => `Você não é mais membro de ${name}.`,

  // P-MODERATION-SCALE: purges, prunes, slow mode and the new-member wait.
  deleteRecentMessages: "Excluir mensagens recentes",
  deleteRecentMessagesTitle: (name: string) => `Excluir as mensagens de ${name}?`,
  deleteRecentMessagesDetail:
    "Elas somem para todos, com os anexos e reações. Isso não pode ser desfeito.",
  deleteMessagesConfirm: "Excluir mensagens",
  purgeWindowLabel: "Mensagens de",
  banPurgeLabel: "Também excluir as mensagens dessa pessoa",
  purgeWindows: {
    none: "Não excluir nenhuma",
    hour: "Última hora",
    day: "Últimas 24 horas",
    week: "Últimos 7 dias",
    all: "Todo o período",
  },
  purgeCounting: "Contando…",
  purgeCount: (count: number, formatted: string) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `Pelo menos ${formatted} ${plural.select(count) === "one" ? "mensagem" : "mensagens"} neste dispositivo.`;
  },
  modifiedClientNote: "Um app modificado poderia manter cópias.",
  pruneHeading: "Mensagens antigas",
  pruneHint: "Exclua mensagens antigas de todos os canais para liberar espaço.",
  pruneOpen: "Excluir mensagens antigas…",
  pruneTitle: "Excluir mensagens antigas?",
  pruneDetail:
    "Mensagens mais antigas que isso somem para todos, com os anexos. Isso não pode ser desfeito.",
  pruneAgeLabel: "Mais antigas que",
  pruneAges: { month: "30 dias", quarter: "90 dias", half: "6 meses", year: "1 ano" },
  pruneKeepPinned: "Manter mensagens fixadas",
  pruneCount: (messages: string, attachments: string, oldest: string) =>
    `Pelo menos ${messages} mensagens e ${attachments} anexos neste dispositivo, o mais antigo de ${oldest}.`,
  pruneNothing: "Nada tão antigo neste dispositivo.",
  pruneTypePrompt: (space: string) => `Digite ${space} para confirmar`,
  slowModeLabel: "Modo lento",
  slowModeHint: "Quanto tempo os membros esperam entre mensagens.",
  slowModeChoice: (seconds: number) =>
    seconds === 0
      ? "Desativado"
      : seconds < 60
        ? `${seconds}s`
        : seconds < 3_600
          ? `${seconds / 60}m`
          : `${seconds / 3_600}h`,
  newMemberWaitLabel: "Espera de novos membros",
  newMemberWaitHint:
    "Quanto tempo os novos membros esperam para publicar. No primeiro dia, isso também limita links, arquivos e menções.",
  newMemberWaitChoice: (minutes: number) => (minutes === 0 ? "Desativado" : `${minutes} minutos`),
  settingSaveFailed: (reason: string) => reason.includes("Detail code:") || reason.includes("Ayrıntı kodu:") ? reason : `Não salvo. ${reason}`,
  waitTime: (minutes: number, seconds: number) =>
    minutes > 0 ? `${minutes}m ${String(seconds).padStart(2, "0")}s` : `${seconds}s`,
  composerTooFast: (wait: string) => `Você está enviando mensagens rápido demais. Aguarde ${wait}.`,
  composerSlowModeWait: (wait: string) => `Modo lento. Você pode enviar de novo em ${wait}.`,
  composerNewMemberWait: (wait: string) => `Novos membros esperam antes de publicar: faltam ${wait}.`,
  composerSlowModeOn: (interval: string) => `Modo lento: ${interval}`,
  // #56: a newcomer's first day in a Space with a new-member wait, said before a send.
  newcomerLeft: (left: { unit: "hour" | "minute"; value: number }) => (left.unit === "hour" ? `${left.value} h` : `${left.value} min`),
  composerNewcomer: (left: string) => `Novo por aqui: links, arquivos e menções extras liberam em ${left}`,
  composerNewcomerLink: (left: string) => `Os links liberam em ${left}. Remova o link para enviar.`,
  composerNewcomerMentions: (left: string) => `Limite de 3 menções até ${left} passar. Remova algumas para enviar.`,
  attachNewcomer: (left: string) => `Os arquivos liberam em ${left}`,

  // The moderation pack: a member's timeout, removing several members at once, the raid shortcut and the join guard.
  timeoutMember: "Silenciar temporariamente",
  timeoutMemberTitle: (name: string) => `Silenciar ${name} temporariamente?`,
  timeoutMemberDetail: "A pessoa não pode enviar mensagens neste Space até acabar. Você pode encerrar antes.",
  timeoutDurationLabel: "Duração",
  timeoutDuration: (durationMs: number): string => {
    switch (durationMs) {
      case 60_000:
        return "60 segundos";
      case 300_000:
        return "5 minutos";
      case 600_000:
        return "10 minutos";
      case 3_600_000:
        return "1 hora";
      case 86_400_000:
        return "1 dia";
      case 604_800_000:
        return "1 semana";
      default:
        return `${Math.round(durationMs / 60_000)} minutos`;
    }
  },
  timeoutRemove: "Remover silêncio",
  timeoutRemoved: (name: string) => `${name} já pode enviar mensagens.`,
  timeoutFailed: (name: string) => `Não foi possível alterar o silêncio de ${name}`,
  memberTimedOut: (name: string) => `${name} está em silêncio temporário.`,
  timedOutBadge: (left: string) => `Silêncio · ${left}`,
  timeoutLeft: (left: { unit: "day" | "hour" | "minute" | "second"; value: number }) =>
    `${left.value} ${{ day: "d", hour: "h", minute: "min", second: "s" }[left.unit]}`,
  composerTimedOut: (until: string) => `Você está em silêncio temporário até ${until}.`,
  composerOnboardingPending: "Conclua as boas-vindas para postar",
  selectMembers: "Selecionar membros",
  selectMembersDone: "Concluir seleção",
  selectionCount: (count: number) => (count === 1 ? "1 selecionado" : `${count} selecionados`),
  selectMemberLabel: (name: string) => `Selecionar ${name}`,
  massRemove: "Remover",
  massRemoveTitle: (count: number) =>
    count === 1 ? "Remover 1 membro deste Space?" : `Remover ${count} membros deste Space?`,
  massBanTitle: (count: number) => (count === 1 ? "Banir 1 membro?" : `Banir ${count} membros?`),
  massRemoveConfirm: (count: number) => (count === 1 ? "Remover 1 membro" : `Remover ${count} membros`),
  massBanConfirm: (count: number) => (count === 1 ? "Banir 1 membro" : `Banir ${count} membros`),
  massRemoved: (count: number) => (count === 1 ? "1 membro removido." : `${count} membros removidos.`),
  massBanned: (count: number) => (count === 1 ? "1 membro banido." : `${count} membros banidos.`),
  massSkippedLine: (total: number, details: string) =>
    `${total} ${total === 1 ? "ignorado" : "ignorados"}. ${details}`,
  massSkipReasons: {
    notAllowed: "Não permitido",
    privileged: "Admins e moderadores",
    notMember: "Não são mais membros",
    alreadyBanned: "Já banidos",
  },
  raidLabel: "Banir entradas recentes",
  raidHint: "Bane todos que entraram neste período. Útil durante um ataque.",
  raidWindow: (minutes: number) =>
    minutes < 60 ? `Últimos ${minutes} minutos` : minutes === 60 ? "Última hora" : `Últimas ${minutes / 60} horas`,
  raidAction: "Banir…",
  raidNone: "Ninguém entrou nesse período.",
  raidBanTitle: (count: number) =>
    `Banir ${count} ${count === 1 ? "pessoa que entrou" : "pessoas que entraram"} recentemente?`,
  lockdownLabel: "Bloqueio",
  lockdownHint: "Enquanto estiver ativo, toda nova entrada é recusada.",
  joinRateLabel: "Limite de entradas",
  joinRateHint: "Entradas acima do limite aguardam aprovação.",
  joinRateChoice: (joins: number) => (joins === 0 ? "Desativado" : `${joins} entradas`),
  joinRateWindowLabel: "Período do limite",
  joinRateWindowChoice: (minutes: number) =>
    minutes === 60 ? "1 hora" : minutes === 1 ? "1 minuto" : `${minutes} minutos`,

  // Roles and the Admin class (S36b, owner decision 30).
  adminBadge: "Administrador",
  memberRolesLabel: (name: string) => `Cargos de ${name}`,
  moreRoles: (names: string) => `Mais cargos: ${names}`,
  memberMenuLabel: "Ações de membro",
  memberRolesMenu: "Cargos",
  memberRoleFailed: (roleName: string) => `Não foi possível mudar ${roleName}`,
  manageRoles: "Gerenciar cargos",
  manageRolesLabel: (name: string) => `Gerenciar cargos de ${name}`,
  memberRolesEmpty: "Nenhum cargo ainda. Crie um nas configurações do Space.",
  roleAssignTitle: (name: string, role: string) => `Dar ${role} a ${name}?`,
  roleAssignDetail: (role: string) => `A pessoa recebe todas as permissões que ${role} concede.`,
  roleAssignConfirm: "Dar cargo",
  roleRemoveTitle: (name: string, role: string) => `Remover ${role} de ${name}?`,
  roleRemoveDetail: (role: string) => `A pessoa perde todas as permissões que ${role} concede.`,
  roleRemoveConfirm: "Remover cargo",
  roleNotGrantableHint: "Ele inclui uma permissão que você não tem.",
  roleUpdating: "Salvando…",
  makeAdmin: "Tornar administrador",
  makeAdminTitle: (name: string) => `Tornar ${name} administrador?`,
  makeAdminDetail:
    "Administradores têm todas as permissões. Só você pode removê-los.",
  removeAdmin: "Remover administrador",
  removeAdminTitle: (name: string) => `Remover ${name} como administrador?`,
  removeAdminDetail:
    "A pessoa mantém apenas as permissões que seus cargos e os padrões deste Space dão.",
  // P-SPACE-AUTHZ section 4: a role manager cuts what a member still does with what a change took.
  // A member's person actions, for every reader.
  memberMessage: "Mensagem",
  memberAddFriend: "Adicionar amigo",
  memberAddFriendSending: "Enviando solicitação…",
  memberBlock: "Bloquear…",
  memberUnblock: "Desbloquear…",
  memberRemoveFriend: "Remover amigo…",
  // Ownership offer (ADR 0063): the owner offers the Space to another member; nothing moves until they accept.
  offerOwnership: "Oferecer propriedade",
  offerOwnershipEllipsis: "Oferecer propriedade…",
  offerOwnershipTitle: (space: string, name: string) => `Oferecer ${space} a ${name}?`,
  offerOwnershipDetail: (_name: string) =>
    `A pessoa pode aceitar e se tornar a proprietária. Até então você continua proprietário; quando ela aceitar, você perde os direitos de proprietário e ela pode remover seu status de administrador.`,
  offerInviteWarning:
    "Links de convite e códigos que você criou param de funcionar depois que ela aceitar, a menos que você mantenha a permissão de convidar pessoas.",
  offerContinue: "Continuar",
  offerConfirmTitle: (space: string) => `Oferecer a propriedade de ${space}?`,
  offerConfirmDetail: (name: string) => `Nada muda até ${name} aceitar.`,
  // The words before and after the quoted name the owner types (the Space's, else the heir's).
  offerTypeBefore: (_kind: "space" | "owner") => "Digite",
  offerTypeAfter: (kind: "space" | "owner") =>
    kind === "space" ? "para oferecê-lo." : "para oferecê-lo à pessoa.",
  offerDone: (name: string, space: string) => `Oferecido ${space} a ${name}.`,
  offerRejected: "Só o proprietário pode oferecer este Space, e somente a outro membro.",
  memberNoLongerMember: (name: string) => `${name} não é mais membro deste Space.`,
  offerSelf: "Você não pode oferecer o Space para si.",
  offerStale: "A propriedade deste Space mudou nesse meio-tempo.",
  offeredToWaiting: (name: string) => `Oferecido a ${name}: aguardando a aceitação`,
  offerWithdraw: "Retirar",
  offerWithdrawn: "Oferta de propriedade retirada.",
  ownershipOfferFrom: (owner: string, space: string) =>
    `${owner} ofereceu a você a propriedade de ${space}`,
  ownershipAccept: "Aceitar propriedade",
  ownershipAcceptTitle: (space: string) => `Aceitar a propriedade de ${space}?`,
  ownershipAcceptDetail:
    "A propriedade muda de mãos agora. Você não pode devolvê-la sozinho.",
  ownershipAccepted: (space: string) => `Agora ${space} é seu.`,
  ownershipDecline: "Recusar",
  ownershipDeclined: "Oferta de propriedade recusada.",
  rolesLoading: "Carregando cargos…",
  rolesEmpty: "Nenhum cargo ainda.",
  createRole: "Criar cargo",
  createRoleTitle: "Criar um cargo",
  editRoleLabel: (name: string) => `Editar ${name}`,
  editRoleTitle: (name: string) => `Editar ${name}`,
  deleteRole: "Excluir",
  deleteRoleLabel: (name: string) => `Excluir ${name}`,
  deleteRoleTitle: (name: string) => `Excluir o cargo ${name}?`,
  deleteRoleDetail: "Todos que o possuem perdem as permissões dele. Isso não pode ser desfeito.",
  roleNameLabel: "Nome do cargo",
  roleNameRequired: "Digite um nome para o cargo.",
  roleNameInvalid: "Use um nome mais curto, sem caracteres especiais.",
  roleMemberCount: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(count) === "one" ? "membro" : "membros"}`;
  },
  rolePermissionSummary: (labels: readonly string[], more: number): string => {
    if (labels.length === 0) return "Nenhuma permissão";
    const named = labels.join(", ");
    return more > 0 ? `${named} +${more} mais` : named;
  },
  permissionNotHeldHint: "Você não tem esta permissão, então não pode concedê-la.",
  roleAllPermissions: "Todas as permissões",
  roleAllPermissionsDetail: "Seleciona todas as permissões. Só o proprietário do Space pode nomear administradores.",
  roleMaskRestrictedTitle: "Não é possível salvar o cargo",
  roleMaskRestricted: "Para salvar, remova as permissões selecionadas que você não tem, ou peça a alguém que as tenha.",
  roleAllPermissionsNotHeld: "Você precisa de todas as permissões para usar este atalho.",
  permissionGroupLabel: (group: "general" | "voice" | "moderation" | "management"): string => {
    switch (group) {
      case "general":
        return "Geral";
      case "voice":
        return "Voz";
      case "moderation":
        return "Moderação";
      case "management":
        return "Gerenciamento";
    }
  },
  permissionLabel: (permission: ScopedPermission): string => {
    switch (permission) {
      case "add_reactions":
        return "Adicionar reações";
      case "attach_files":
        return "Anexar arquivos";
      case "view_channel":
        return "Ver canais";
      case "send_message":
        return "Enviar mensagens";
      case "join_voice":
        return "Entrar na voz";
      case "speak":
        return "Falar";
      case "stream":
        return "Transmitir";
      case "use_soundboard":
        return "Usar o soundboard";
      case "delete_others_messages":
        return "Excluir mensagens dos outros";
      case "kick":
        return "Remover membros";
      case "ban":
        return "Banir membros";
      case "unban":
        return "Desbanir membros";
      case "invite":
        return "Convidar pessoas";
      case "install_app":
        return "Instalar apps";
      case "manage_channels":
        return "Gerenciar canais";
      case "manage_expressions":
        return "Gerenciar expressões";
      case "manage_roles":
        return "Gerenciar cargos";
      case "manage_sounds":
        return "Gerenciar sons";
      case "manage_space":
        return "Gerenciar Space";
      case "mirror_space":
        return "Espelhar este Space";
      case "edit_info":
        return "Editar detalhes do Space";
      case "moderate_members":
        return "Silenciar membros temporariamente";
      case "moderate_messages":
        return "Moderar mensagens";
      case "pin_messages":
        return "Fixar mensagens";
      case "create_threads":
        return "Criar tópicos";
      case "send_in_threads":
        return "Escrever em tópicos";
      case "manage_threads":
        return "Gerenciar tópicos";
    }
  },

  // Private, read-only and announcement channels (S36c, owner decisions 32 and 34).
  privateChannel: "Canal privado",
  channelGranteesLegend: "Quem pode ler e escrever",
  granteeEveryone: "Todos",
  granteeDeletedRole: "Cargo excluído",
  granteeYou: (name: string) => `${name} (você)`,
  channelModeLabel: (mode: "read_write" | "read_only"): string =>
    mode === "read_write" ? "Ler e escrever" : "Somente leitura",
  readOnlyChannelNote: "Você pode ler este canal, mas não publicar nele.",
  channelSettings: "Configurações do canal",
  channelSettingsTitle: (channelName: string) => `Configurações de #${channelName}`,
  channelAccessHeading: "Acesso",
  channelAccessLoading: "Carregando acesso…",
  channelAccessPrivateNote:
    "Privado: só estas pessoas, o proprietário e os administradores podem lê-lo.",
  channelAccessOpenNote: "Todos os membros podem ler este canal.",
  revokeAccess: "Remover",
  revokeAccessLabel: (name: string) => `Remover o acesso de ${name}`,
  revokeAccessTitle: (name: string) => `Remover o acesso de ${name}?`,
  revokeAccessDetail:
    "A pessoa perde o acesso, a menos que um cargo ou o status de administrador ainda permita.",
  addAccessHeading: "Adicionar acesso",
  addAccessGranteeLabel: "Membro ou cargo",
  addAccessGranteePlaceholder: "Escolha quem…",
  addAccessGranteeRequired: "Escolha um membro ou cargo.",
  addAccessModeLabel: "Permissão",
  addAccess: "Adicionar",
  addAccessNoneLeft: "Todos que poderiam ser adicionados já têm acesso.",
  addAccessRule: "Adicionar regra",
  editAccessLabel: (name: string) => `Editar o acesso de ${name}`,
  editAccessTitle: (name: string) => `Acesso de ${name}`,
  saveAccess: "Salvar",
  editAccessNeedsAnotherGrant: "Mantenha outra regra de acesso para você antes de editar esta regra.",
  addAccessHistoryLabel: "Pode ver mensagens anteriores",

  // A channel's permission rules (7f): what a role or everyone may add, attach, pin or stream here.
  channelPermissionsHeading: "Permissões",
  channelPermissionsLoading: "Carregando permissões…",
  channelPermissionsEmpty: "Nenhuma regra. Os membros usam as permissões do Space aqui.",
  addPermissionRuleHeading: "Adicionar regra de permissão",
  permissionRuleTargetLabel: "Cargo ou todos",
  permissionRuleTargetRequired: "Escolha um cargo ou todos.",
  editPermissionRuleLabel: (name: string) => `Editar permissões de ${name}`,
  editPermissionRuleTitle: (name: string) => `Permissões de ${name}`,
  permissionChoiceLabel: (choice: "inherit" | "allow" | "deny"): string => {
    switch (choice) {
      case "inherit":
        return "Padrão";
      case "allow":
        return "Permitir";
      case "deny":
        return "Negar";
    }
  },
  permissionRuleAllowed: (labels: string) => `Permitir: ${labels}`,
  permissionRuleDenied: (labels: string) => `Negar: ${labels}`,
  removePermissionRule: "Remover",
  removePermissionRuleLabel: (name: string) => `Remover a regra de ${name}`,
  removePermissionRuleTitle: (name: string) => `Remover a regra de ${name}?`,
  removePermissionRuleDetail: "As permissões neste canal voltam ao que o Space concede.",
  removeCategoryPermissionRuleDetail: "As permissões nesta categoria voltam ao que o Space concede.",
  categoryPermissionsTitle: (name: string) => `Permissões de ${name}`,
  categoryPermissionsEmpty: "Nenhuma regra. Os canais sincronizados com esta categoria usam as permissões do Space.",
  // A channel's standing against its category's permissions (synced or its own).
  syncWithCategory: "Sincronizar com a categoria",
  syncWithCategoryTitle: (channel: string, category: string) => `Sincronizar #${channel} com ${category}?`,
  syncWithCategoryDetail: "As regras de permissão do próprio canal são substituídas pelas da categoria.",
  syncWithCategoryConfirm: "Sincronizar",
  syncedWithCategoryToast: "Sincronizado com a categoria",
  permissionsSyncedWith: (category: string) => `Sincronizado com ${category}`,
  permissionsFollowTip: "Um canal segue uma categoria só depois que você aplica as configurações dela. Movê-lo não muda nada.",
  permissionsFollows: (name: string, archived: boolean): string => (archived ? `Segue ${name} (excluída)` : `Segue ${name}`),
  keepOwn: "Manter como próprio",
  keepOwnTitle: (channel: string) => `Manter as permissões de #${channel} como próprias?`,
  keepOwnDetail: "Nada muda para os membros agora. Mudanças posteriores na categoria deixam de alcançar o canal.",
  keptOwnToast: "As permissões agora são do próprio canal",
  moveSyncTitle: (category: string) => `Aplicar as configurações de ${category}?`,
  moveSyncDetail: "Mover um canal nunca muda quem pode fazer o quê. Aplique as configurações da categoria ou mantenha as permissões do canal como estão.",
  moveKeepPermissions: "Manter permissões",
  permissionsOwn: "Permissões próprias",
  attachFilesNotAllowed: "Você não pode anexar arquivos neste canal.",

  copyLink: "Copiar link",
  copied: "Copiado",
  copyFailed: "Não foi possível copiar para a área de transferência.",

  joinWithLink: "Entrar com um código ou link",
  joinWithLinkTitle: "Entrar em um Space",
  joinPreviewInviteOnly: "Este Space exige um convite pessoal.",
  // The join screen's preview notice: the preview loads only when asked; Join never waits for it.
  joinPreviewNotice: {
    loading: "Carregando Space…",
    failed: "Não foi possível carregar a prévia. Você ainda pode entrar.",
    previewsOff: "As prévias de links estão desativadas nos Ajustes, então os detalhes do Space não são carregados. Você ainda pode entrar.",
    privateMode: "O modo privado está ativado, então nenhuma prévia é carregada. Você ainda pode entrar.",
    stillJoin: "Você ainda pode entrar.",
    retry: "Tentar de novo",
  },
  spaceFull: "Este Space está cheio",
  joinLinkRequired: "Digite um código de convite ou cole um link.",
  joinDisplayNameLabel: "Nome para o proprietário",
  joinDisplayNameHint: "Mostrado apenas se a entrada precisar da aprovação do proprietário.",
  joinNoteLabel: "Observação para o proprietário",
  joinNoteTooLong: "Esta observação é longa demais.",
  joinHistoryLabel: "Histórico",
  joinHistoryLast7Days: "7 dias",
  joinHistoryLast30Days: "30 dias",
  joinHistoryLast90Days: "90 dias",
  joinHistoryAll: "Tudo",
  join: "Entrar",
  joining: "Entrando…",
  close: "Fechar",

  // Join policy, join link and requests (S7b2c, brief item 3, owner decision 23).
  spaceSettings: "Configurações do Space",
  mirrorOnDevice: "Espelhar neste dispositivo",
  mirrorBadge: "Espelho",
  mirrorBadgeHelp: "Mantém o histórico e os arquivos deste Space disponíveis.",
  mirrorIndicator: "Este dispositivo mantém este Space disponível para os outros",
  mirrorEnable: "Ativar espelho",
  mirrorHelp: "Mantém o histórico e os arquivos deste Space aqui para os membros. O Yappers precisa continuar em execução.",
  mirrorNotSaved: "A configuração de espelho não foi salva. Tente de novo.",
  grantBotMirror: "Permitir que este bot espelhe o Space",
  mirrorRole: "Espelhar Space",
  mirrorSpacePermissionDescription: "Pode manter uma cópia completa deste Space e compartilhá-la com os membros.",
  mirrorNotPermitted: "Seu cargo não permite espelhar este Space.",
  mirrorRevoked: "O espelhamento parou: seu cargo não permite mais.",
  mirrorLimit: "Limite de armazenamento",
  mirrorLimitUnlimited: "Ilimitado",
  mirrorLimitCustom: "Personalizado",
  mirrorLimitCustomLabel: "Limite personalizado",
  mirrorLimitCustomRange: "Pelo menos 1 GB",
  mirrorUsage: (held: string, limit: string): string => `${held} de ${limit} neste dispositivo`,
  mirrorUsageUnlimited: (held: string): string => `${held} neste dispositivo (Ilimitado)`,
  mirrorAtLimit: "Limite do espelho atingido: nenhum arquivo novo é mantido para este Space.",
  mirrorOffTitle: "Desativar o espelho?",
  mirrorOffHelp: "Este dispositivo para de manter e compartilhar o histórico e os arquivos deste Space.",
  mirrorTurnOff: "Desativar espelho",
  mirrorFreeKept: (size: string): string => `Também excluir os ${size} guardados para este Space`,
  mirrorFreed: (size: string): string => `Excluídos os ${size} guardados para este Space.`,
  mirrorPausedDiskFull: "Espelhamento pausado: este disco está quase cheio.",
  wakerOnDevice: "Despertar membros adormecidos",
  wakerHelp: "Envia um despertar sem conteúdo pela caixa de correio de cada membro adormecido enquanto este dispositivo está aberto.",
  wakerNotSaved: "O controle de despertar não foi salvo. Tente de novo.",
  wakerNotPermitted: "Seu cargo não permite despertar os membros deste Space.",
  keysNeedUpdate: "As chaves não são trocadas aqui após remoções até você atualizar o Yappers. Atualize ou peça ao dono para trocá-las.",
  settingsPanelTitle: "Configurações do Space",
  joinPolicyHeading: "Quem pode entrar",
  joinPolicyLoading: "Carregando política de entrada…",
  joinPolicyLabel: (policy: "invite_only" | "approval" | "open"): string => {
    switch (policy) {
      case "invite_only":
        return "Somente por convite";
      case "approval":
        return "Link e aprovação";
      case "open":
        return "Qualquer pessoa com um link";
    }
  },
  joinLinkCreate: "Criar link de entrada",
  joinSettingsOpen: "Configurações de entrada",
  joinLinkCreating: "Criando link de entrada…",
  joinLinkUnavailable: "Defina a política para permitir links antes de criar um.",
  // Join links as records (6e E1): their own expiry, use limit and approval.
  joinLinkExpiryLabel: "Expira após",
  joinLinkExpiry: (lifetimeMs: number | null): string => {
    if (lifetimeMs === null) return "Nunca";
    const plural = new Intl.PluralRules("pt-BR");
    const hours = lifetimeMs / 3_600_000;
    if (hours < 1) return `${Math.round(hours * 60)} minutos`;
    if (hours < 24) return plural.select(hours) === "one" ? `${hours} hora` : `${hours} horas`;
    const days = hours / 24;
    return plural.select(days) === "one" ? `${days} dia` : `${days} dias`;
  },
  joinLinkUsesLabel: "Usos máximos",
  joinLinkUses: (uses: number | null): string => {
    if (uses === null) return "Sem limite";
    const plural = new Intl.PluralRules("pt-BR");
    return plural.select(uses) === "one" ? `${uses} uso` : `${uses} usos`;
  },
  joinLinkApprovalLabel: "Aprovar cada entrada",
  joinLinksHeading: "Links ativos",
  joinLinksLoading: "Carregando links…",
  joinLinkUsed: (uses: number, maxUses: number | null): string => {
    const plural = new Intl.PluralRules("pt-BR");
    if (maxUses === null) {
      return `Usado ${uses} ${plural.select(uses) === "one" ? "vez" : "vezes"}`;
    }
    return `${uses} de ${maxUses} usos`;
  },
  joinLinkLeft: (remaining: Remaining | null): string => {
    if (remaining === null) return "Sem validade";
    const plural = new Intl.PluralRules("pt-BR");
    switch (remaining.unit) {
      case "expired":
        return "Expirado";
      case "minutes":
        return `${remaining.count} min restantes`;
      case "hours":
        return `${remaining.count} h restantes`;
      case "days":
        return `${remaining.count} ${plural.select(remaining.count) === "one" ? "dia restante" : "dias restantes"}`;
    }
  },
  joinLinkStopped: "Não funciona mais",
  joinLinkNeedsApproval: "Aprovação",
  joinLinkOtherDevice: "Criado em outro dispositivo",
  joinLinkCopyLabel: (index: number): string => `Copiar link ${index}`,
  joinLinkRevoke: "Revogar",
  joinLinkRevokeLabel: (index: number): string => `Revogar link ${index}`,
  joinLinkRevokeTitle: "Revogar este link?",
  joinLinkRevokeDetail: "Ninguém poderá entrar com ele depois disso.",
  joinLinkRevokeConfirm: "Revogar link",
  joinSurge: (joins: number, until: string): string => {
    const plural = new Intl.PluralRules("pt-BR");
    return `Possível ataque: ${joins} ${plural.select(joins) === "one" ? "entrada" : "entradas"} na última hora. Entradas por link exigem aprovação até ${until}.`;
  },

  // New member history policy (S35d, owner decision 55).
  historyPolicyHeading: "Histórico de mensagens",
  historyPolicyLoading: "Carregando configuração de histórico…",
  historyPolicyLabel: "Mostrar histórico a novos membros",
  historyPolicyHint: "Desativado: novos membros veem apenas as mensagens enviadas depois que entram.",

  joinRequestsLoading: "Carregando solicitações…",
  joinRequestsErrorTitle: "Solicitações indisponíveis",
  joinRequestsEmpty: "Nenhuma solicitação pendente.",
  joinRequestsRefused: (count: number, when: string | null): string => {
    const plural = new Intl.PluralRules("pt-BR");
    const base = plural.select(count) === "one"
      ? "1 solicitação foi recusada porque a lista estava cheia."
      : `${count} solicitações foram recusadas porque a lista estava cheia.`;
    return when === null ? base : `${base} A última foi ${when}.`;
  },
  joinRequestUnnamed: "Alguém",
  approveRequest: "Aprovar",
  denyRequest: "Recusar",
  // #35: the requests this device sent, in the Spaces list; #36: the requests an approver sees.
  pendingJoinsTitle: "Solicitações enviadas",
  pendingJoinWaiting: "Aguardando aprovação",
  pendingJoinWaitingForMember: "Aguardando um membro",
  pendingJoinDeclined: "Solicitação recusada",
  pendingJoinHoverWaiting: "Esperando alguém te deixar entrar",
  pendingJoinHoverWaitingForMember: "Esperando um membro ficar online para te deixar entrar",
  pendingJoinHoverDeclined: "Sua solicitação foi recusada",
  pendingJoinUnnamed: "Um Space",
  pendingJoinCancel: "Cancelar solicitação",
  pendingJoinDismiss: "Dispensar",
  pendingJoinCancelTitle: (name: string) => `Cancelar sua solicitação para entrar em ${name}?`,
  pendingJoinCancelDescription: "Você pode pedir de novo com o mesmo código ou link.",
  joinRequestSent: "Solicitação enviada",
  joinRequestSentDetail: "O Space aparece na sua lista enquanto espera aprovação.",
  joinQueued: "Entrada na fila",
  joinQueuedDetail: "Vamos pedir de novo quando um membro ficar on-line.",
  joinDeclined: (name: string) => `${name} recusou sua solicitação`,
  openSpace: "Abrir",
  joinRequestsReview: "Revisar",
  joinRequestsTitle: "Solicitações de entrada",
  joinRequestsCount: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(count) === "one" ? "solicitação de entrada" : "solicitações de entrada"}`;
  },
  approveAllRequests: (count: number) => `Aprovar todas (${count})`,
  approveAllTitle: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return plural.select(count) === "one" ? "Aprovar 1 solicitação?" : `Aprovar ${count} solicitações?`;
  },
  approveAllDescription: "Cada pessoa entra no Space agora.",
  // #52: the person-or-role picker.
  searchPersonOrRolePlaceholder: "Buscar pessoas ou cargos",
  searchPersonPlaceholder: "Buscar pessoas",
  searchPersonHint: "Digite um nome para encontrar pessoas.",
  searchingMembers: "Buscando…",
  searchMembersFailed: "Não foi possível carregar os resultados. Tente de novo.",
  searchNoMatch: "Nenhum resultado.",
  searchShowMore: "Mostrar mais",
  removeGrantee: (name: string) => `Remover ${name}`,

  // Space avatar (S7b2c, brief item 4, owner decision 22).
  spaceAvatarLabel: (name: string) => `Ícone de ${name}`,
  setAvatar: "Definir ícone",
  changeAvatar: "Mudar ícone",
  removeAvatar: "Remover ícone",

  // Categories and channel ordering (S7b2c, brief item 5).
  manageCategories: "Gerenciar categorias",
  manageCategoriesTitle: "Gerenciar categorias",
  newCategoryNameLabel: "Nome da nova categoria",
  categoryNameRequired: "Digite um nome para a categoria.",
  createCategory: "Criar categoria",
  categoriesEmpty: "Nenhuma categoria ainda.",
  categoryChannelCount: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(count) === "one" ? "canal" : "canais"}`;
  },
  archiveCategory: "Arquivar",
  moveChannelUp: "Mover canal para cima",
  moveChannelDown: "Mover canal para baixo",
  moveChannelToCategory: "Mover para categoria",

  // Text and voice channels (plan slice V9, owner decision 43); the type cards' own words are in
  // `createForms` (`channelKindLabel`).
  channelTypeLegend: "Tipo de canal",

  // The Spaces route rebuilt on the shell (plan 7.9, design-system 10.2 and 10.8).
  noSpacesNavNote: "Os Spaces que você cria ou em que entra aparecem no seletor.",
  pickChannelTitle: "Escolha um canal",
  noChannelsTitle: "Nenhum canal ainda",
  channelMissingTitle: "Este canal não está aqui",
  channelMissingDescription: "Ele foi excluído, ou você não tem mais acesso a ele.",
  spaceDepartedTitle: "Você não é mais membro",
  invitePeople: "Convidar pessoas",
  markAllRead: "Marcar tudo como lido",
  markAllReadFailed: "Não foi possível marcar o Space como lido.",
  spaceMenu: (name: string) => `Menu de ${name}`,
  changeBackdrop: "Mudar plano de fundo…",
  backdropTitle: (name: string) => `Plano de fundo de ${name}`,
  backdropDescription: "Somente neste dispositivo.",
  backdropLegend: "Plano de fundo",
  backdropSave: "Salvar plano de fundo",
  optional: "Opcional",
  channelActions: (channelName: string) => `Ações de #${channelName}`,
  moveFailed: (channelName: string) => `Não foi possível mover #${channelName}`,
  privateLabel: "Privado",
  readOnlyLabel: "Somente leitura",
  timelineDegradedTitle: "Não foi possível atualizar o canal",
  removedMemberMayRead: "Um membro removido ainda pode ler novas mensagens aqui até um administrador ficar on-line.",
  channelStartLine: "Este é o começo do canal.",
  channelStartDivider: (channelName: string) => `Início de #${channelName}`,
  groupStartDivider: (groupName: string) => `Início de ${groupName}`,
  groupStartWelcome: (groupName: string) => `Boas-vindas ao ${groupName}`,
  groupStartLine: "Este é o começo do grupo.",
  authorYou: "Você",
  today: "Hoje",
  yesterday: "Ontem",
  jumpToNewest: (count: number) => {
    if (count === 0) return "Ir para a mais recente";
    const plural = new Intl.PluralRules("pt-BR");
    return plural.select(count) === "one" ? "1 nova mensagem" : `${count} novas mensagens`;
  },
  newMessagesDivider: "Novas mensagens",
  newMessageAnnouncement: (name: string, text: string) => `${name}: ${text}`,
  olderFailed: "Não foi possível carregar mensagens mais antigas.",
  newerFailed: "Não foi possível carregar mensagens mais novas.",
  messageActions: "Ações da mensagem",
  copyText: "Copiar texto",
  deleteMessageTitle: "Excluir esta mensagem?",
  deleteMessageDetail: (channelName: string) =>
    `Ela é removida para todos em #${channelName}.`,
  deleteFailed: "Não foi possível excluir a mensagem",

  // Polls.
  pollCreate: "Criar enquete",
  pollQuestion: "Pergunta",
  pollOption: "Opção",
  pollAddOption: "Adicionar opção",
  pollRemoveOption: "Remover opção",
  pollSingleChoice: "Escolha única",
  pollMultipleChoice: "Múltipla escolha",
  pollShowVoters: "Mostrar quem votou",
  pollShowVotersNote: "Desativado mostra só as contagens. Os votos continuam assinados, então membros que verificarem podem ver quem votou.",
  pollCountsOnly: "Somente contagens",
  pollNoEnd: "Sem fim",
  pollOneHour: "1 hora",
  pollOneDay: "1 dia",
  pollThreeDays: "3 dias",
  pollOneWeek: "1 semana",
  pollVotes: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return plural.select(count) === "one" ? `${count} voto` : `${count} votos`;
  },
  pollVoters: "Quem votou",
  pollEnded: "Encerrada",
  pollEnd: "Encerrar enquete",
  pollEndTitle: "Encerrar esta enquete?",
  pollEndDetail: "Ninguém pode votar depois disso. Os resultados continuam visíveis.",
  pollFailed: "Não foi possível atualizar a enquete",
  pollCreateFailed: "Não foi possível criar a enquete",
  pollVotersLoading: "Carregando quem votou…",
  pollVotersEmpty: "Ninguém escolheu esta opção ainda.",
  pollLoadMore: "Carregar mais",
  pollVotersFailed: "Não foi possível carregar quem votou.",
  pollOptionAria: (option: string, count: number, percent: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${option}, ${count} ${plural.select(count) === "one" ? "voto" : "votos"}, ${percent} por cento`;
  },
  pollEndsIn: (label: string) => `Termina em ${label}`,
  pollCreateAction: "Criar",
  pollCounter: (used: number, max: number) => `${used}/${max}`,

  // Reactions and pins (S42d).
  reactionsLabel: "Reações",
  addReaction: "Adicionar reação",
  reactionPickerLabel: "Escolher uma reação",
  reactionChipLabel: (emoji: string, count: number, mine: boolean) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${emoji} ${count} ${plural.select(count) === "one" ? "reação" : "reações"}${mine ? ", incluindo a sua" : ""}`;
  },
  reactorsLoading: "Carregando quem reagiu…",
  reactorsFailed: "Não foi possível carregar quem reagiu.",
  reactors: (names: readonly string[], more: number, emoji: string) => {
    const total = names.length + more;
    const plural = new Intl.PluralRules("pt-BR");
    return `${names.join(", ")}${more > 0 ? ` e mais ${more}` : ""} ${plural.select(total) === "one" ? "reagiu" : "reagiram"} com ${emoji}`;
  },
  reactionFailed: "Não foi possível atualizar sua reação",
  pinMessage: "Fixar mensagem",
  unpinMessage: "Desafixar mensagem",
  pinnedMarker: "Fixada",
  pinFailed: "Não foi possível fixar a mensagem",
  unpinFailed: "Não foi possível desafixar a mensagem",
  pinnedMessages: "Mensagens fixadas",
  pinnedPanelTitle: (channelName: string) => `Fixadas em #${channelName}`,
  pinnedListLabel: (channelName: string) => `Mensagens fixadas em #${channelName}`,
  pinnedClose: "Fechar mensagens fixadas",
  pinnedLoading: "Carregando mensagens fixadas…",
  pinnedErrorTitle: "Não foi possível carregar as fixadas",
  pinnedEmpty: "Nenhuma mensagem fixada neste canal ainda.",
  pinnedMore: "Mostrar mais",
  pinnedLoadingMore: "Carregando mais fixadas…",
  pinnedMoreFailed: "Não foi possível carregar mais fixadas.",
  messageSentDescription: "Neste dispositivo; ainda não entregue a ninguém",
  messageDeliveredDescription: "Entregue a um dispositivo de outra pessoa",
  counter: (value: string, max: string) => `${value} / ${max}`,
  sendFailed: (reason: string) => reason.includes("Detail code:") || reason.includes("Ayrıntı kodu:") ? reason : `Não foi possível enviar. ${reason}`,
  sent: "Enviada",
  // A message the send queue still holds (MC3 finding F2).
  messageQueued: "Aguardando envio",
  messageSending: "Enviando",
  messageNotSent: "Não enviada",
  discardMessage: "Descartar",
  editingMessage: "Editando mensagem",
  keyEscape: "Esc",
  keyEnter: "Enter",
  editHintCancel: "para cancelar,",
  editHintSave: "para salvar",
  editedMessageDeleted: "Esta mensagem foi excluída",
  composerLabel: (channelName: string) => `Mensagem #${channelName}`,
  searchClear: "Limpar busca",
  searchResultsTitle: (channelName: string) => `Resultados em #${channelName}`,
  searchResultCount: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(count) === "one" ? "resultado" : "resultados"}`;
  },
  searchNoneYet: "Nenhum resultado ainda. Mensagens mais antigas ainda não foram buscadas.",
  searchNoMore: "Não há mais resultados",
  searchMoreFailed: "Não foi possível carregar mais resultados.",
  searchJumpFurther: "Esta mensagem está mais atrás do que o histórico carregado.",
  searchKeepLoading: "Continuar carregando",
  searchJumpMissing: "Esta mensagem não está mais no histórico do canal.",
  searchJumpFailed: "Não foi possível carregar mensagens mais antigas. Tente de novo.",
  // Messages from someone the reader blocked (plan slice S40): collapsed until shown.
  blockedMessages: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(count) === "one" ? "mensagem de alguém que você bloqueou" : "mensagens de alguém que você bloqueou"}`;
  },
  blockedShow: "Mostrar",
  blockedHide: "Ocultar",
  spaceMenuUnnamed: "Menu do Space",
  channelMoved: (channelName: string) => `#${channelName} movido`,
  emptyChannelWelcome: (channelName: string) => `Boas-vindas ao #${channelName}`,
  emptyChannelText: "Este é o começo do canal.",
  emptyChannelCaption: "Nenhuma mensagem ainda. Diga olá.",
  attachmentSavedOffline: "No dispositivo",

  errorMessage: (code: string | null): string => commandErrorMessage("pt-BR", code, "scopedSpaces.errorMessage"),
} as const;
