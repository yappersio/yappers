// Catalog of Spaces management (design-system 10.4 to 10.7): members, roles,
// moderation, invites, Space and channel settings. New and moved keys only;
// the old ones stay in scopedSpaces until P3-z. Owned by P4.

import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";

export const spaceAdminMessages = {
  moderationLog: {
    title: "Registro de moderação",
    description: "Ações de moderação vistas neste dispositivo.",
    refresh: "Atualizar",
    loading: "Lendo registros locais…",
    unavailable: "Você não pode ver o histórico de moderação.",
    failed: "Não foi possível ler o histórico de moderação.",
    emptyPage: "Nenhum registro visível nesta página.",
    partial: "Só parte do histórico é mostrada. Pode haver mais.",
    stale: "Novos registros podem ter chegado. Atualize para começar de novo.",
    next: "Próximos registros",
    captured: "Lido neste dispositivo",
    authorTime: "Horário informado pelo autor",
    account: "Conta",
    targetAccount: "Conta alvo",
    channel: "Canal",
    targetRecord: "ID do registro alvo",
    role: "Cargo",
    record: "ID do registro",
    statuses: {
      effective: "Em vigor",
      without_effect: "Sem efeito",
      held: "Retido"
    },
    reasons: {
      rules_without_effect: "As regras atuais não dão efeito a este registro.",
      awaiting_evidence: "Retido até os detalhes que faltam chegarem.",
      invalid_target: "O alvo não satisfaz as regras desta ação."
    },
    void: "Desfazer",
    voidTitle: "Desfazer esta mudança?",
    voidDetail: "Tudo o que essa mudança tirou volta para todos os membros, como se nunca tivesse acontecido.",
    voidConfirm: "Desfazer mudança",
    actions: {
      message_deleted: "Exclusão de mensagem",
      member_kicked: "Remoção de membro",
      member_banned: "Banimento de membro",
      member_unbanned: "Desbanimento de membro",
      space_updated: "Mudança nas configurações do Space",
      space_archived: "Mudança de arquivamento do Space",
      channel_created: "Criação de canal",
      channel_updated: "Mudança nas configurações do canal",
      channel_archived: "Mudança de arquivamento do canal",
      channel_access_changed: "Mudança de acesso ao canal",
      category_created: "Criação de categoria",
      category_updated: "Mudança de categoria",
      category_archived: "Mudança de arquivamento da categoria",
      role_created: "Criação de cargo",
      role_updated: "Mudança de cargo",
      role_deleted: "Exclusão de cargo",
      role_assigned: "Atribuição de cargo",
      role_unassigned: "Remoção de cargo",
      admin_appointed: "Nomeação de administrador",
      admin_removed: "Remoção de administrador",
      ownership_offered: "Oferta de propriedade",
      ownership_accepted: "Propriedade aceita",
      ownership_offer_closed: "Oferta de propriedade encerrada",
      word_filter_changed: "Mudança no filtro de palavras",
      member_purged: "Exclusão de mensagens de membro",
      content_pruned: "Exclusão de mensagens antigas",
      slow_mode_set: "Mudança no modo lento",
      new_member_wait_set: "Mudança na espera de novos membros",
      sound_added: "Som adicionado",
      sound_updated: "Mudança de som",
      sound_removed: "Remoção de som",
      permissions_changed: "Mudança de permissões",
      loss_voided: "Mudança desfeita pelo proprietário",
      member_timed_out: "Silêncio de membro",
      member_timeout_lifted: "Silêncio removido",
      space_locked_down: "Mudança do bloqueio",
      join_guard_set: "Mudança do limite de entradas",
      onboarding_set: "Mudança das boas-vindas",
      onboarding_disabled: "Boas-vindas desativadas",
      unknown: "Alteração"
    },
    timedOutUntil: (until: string) => `Silêncio até ${until}`,
    joinGuardLine: (joins: number, minutes: number) =>
      joins === 0 ? "Limite de entradas desativado" : `No máximo ${joins} entradas a cada ${minutes} minutos`,
    count: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "registro" : "registros"} nesta página`;
    },
  },
  // Members panel: titles and counts, in each concept's words.
  membersTitle: "Membros",
  hereNowTitle: "Aqui agora",
  peersTitle: "Conexões",
  spaceKicker: "Space",
  membersCount: (total: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${total} ${plural.select(total) === "one" ? "membro" : "membros"}`;
  },
  totalCount: (total: number) => `${total} no total`,
  onlineOf: (online: number, total: number) => `${online} de ${total}`,
  onlineAndTotal: (online: number, total: number) => `${online} on-line · ${total} no total`,
  ofTotalOnline: (total: number) => `de ${total} on-line`,
  onlineCaps: "On-line",
  membersCaps: "Membros",
  sections: {
    all: "Membros",
    online: "On-line",
    hereNow: "Aqui agora",
    away: "Ausentes",
    offline: "Off-line",
    direct: "Direto",
    relayed: "Via relay",
    reachable: "On-line",
  },
  // Rows: what presence proved, and this device's path.
  you: "Você",
  youSuffix: "(você)",
  youTag: "Você",
  ownStatusHidden: "Status oculto",
  online: "On-line",
  offline: "Off-line",
  lastSeen: (ago: string) => `Visto pela última vez ${ago}`,
  lastSeenNow: "Visto pela última vez agora mesmo",
  lastSeenNowShort: "agora",
  pathDirect: "direto",
  pathRelayed: "via relay",
  linkDirect: "Direto",
  linkRelay: "Relay",
  rtt: (ms: number) => `${ms} ms`,
  // Finding a member (Aperture).
  findMember: "Encontrar membro",
  findClose: "Fechar busca",
  findClear: "Limpar",
  findPlaceholder: "Nome",
  findNone: "Nenhum membro tem esse nome.",
  onlyYou: "Só você está aqui. Convide pessoas pelo menu do Space.",
  moderationUnavailable: "Ações de membro indisponíveis",
  // Feet.
  offlineCount: (count: number) => `${count} off-line`,
  offlineReach: "As mensagens chegam quando voltarem",
  showAll: (total: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return plural.select(total) === "one" ? "Mostrar o membro" : `Mostrar todos os ${total} membros`;
  },
  showHereNow: "Mostrar quem está aqui",
  botsCount: (count: number) => (count === 1 ? "1 bot" : `${count} bots`),
  membersBreakdown: (total: number, people: number, bots: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    const members = `${total} ${plural.select(total) === "one" ? "membro" : "membros"}`;
    const persons = `${people} ${plural.select(people) === "one" ? "pessoa" : "pessoas"}`;
    return `${members} (${persons} · ${bots === 1 ? "1 bot" : `${bots} bots`})`;
  },
  spaceIdLabel: "ID do Space",
  linkedPeers: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    if (count === 0) return "Nenhuma conexão ativa agora";
    return plural.select(count) === "one" ? "Conectado a 1 pessoa" : `Conectado a ${count} pessoas`;
  },
  directCount: (count: number) => `${count} diretos`,
  relayedCount: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return plural.select(count) === "one" ? `${count} por relay` : `${count} por relay`;
  },
  shelfNote: (direct: number, relayed: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${direct} ${plural.select(direct) === "one" ? "direto" : "diretos"}, ${relayed} por relay.`;
  },
  waitingForPeers: "Aguardando membros.",
  waitingForPeersDetail: (space: string) =>
    space.length > 0 ? `Ninguém de ${space} está acessível agora.` : "Ninguém está acessível agora.",
  // Moderation.
  banTypePrompt: (name: string) => `Digite ${name} para banir.`,
  // Space settings.
  sectionTitles: {
    space: "Space",
    categories: "Categorias",
    joining: "Entrada",
    requests: "Solicitações de entrada",
    history: "Histórico",
    expressions: "Expressões",
    roles: "Cargos",
    moderation: "Moderação",
    safety: "Segurança",
    members: "Membros",
    sounds: "Sons",
    onboarding: "Boas-vindas",
  },
  // Space settings > Members: who owns the Space, and the owner's transfer.
  ownerLabel: "Proprietário",
  membersLoading: "Carregando membros…",
  transferLabel: "Novo proprietário",
  transferHint: "Você confirma duas vezes antes de qualquer coisa mudar.",
  transferPickRequired: "Escolha um membro da lista.",
  offerNobody: "Não há mais ninguém neste Space para receber a oferta.",
  backdropLabel: "Plano de fundo",
  backdropHint: "Somente neste dispositivo.",
  removeAvatarTitle: "Remover o avatar do Space?",
  removeAvatarDetail: "Todos veem a arte gerada do Space em vez dele.",
  categoriesCount: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(count) === "one" ? "categoria" : "categorias"}`;
  },
  renameCategoryTitle: "Nome da categoria",
  renameCategoryAction: (name: string) => `Renomear ${name}`,
  archiveCategoryAction: (name: string) => `Arquivar ${name}`,
  archiveCategoryTitle: (name: string) => `Arquivar a categoria ${name}?`,
  archiveCategoryDetail: "A categoria some para todos. Os canais e mensagens dela continuam.",
  joinPolicyDescription: (policy: ScopedJoinPolicy) => {
    switch (policy) {
      case "invite_only":
        return "Só entram as pessoas que você convida pelo nome.";
      case "approval":
        return "Qualquer pessoa com o link de entrada pode pedir; você aprova cada solicitação.";
      case "open":
        return "Qualquer pessoa com o link de entrada entra na hora.";
    }
  },
  joinLinkLabel: "Link de entrada",
  // Channel settings.
  granteeKinds: { everyone: "todos", role: "cargo", member: "membro" },
} as const;
