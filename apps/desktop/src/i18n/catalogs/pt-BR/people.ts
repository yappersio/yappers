import { commandErrorMessage } from "../../commandErrors";
import type { ContactSnapshot } from "../../../bridge/backend";



export const peopleMessages = {
  restoreWaiting: "Aguardando a verificação do contato restaurado.",
  unnamedFriend: (tag: string) => `Amigo ${tag}`,
  unnamedPerson: (tag: string) => `Pessoa ${tag}`,
  botBadge: "BOT",
  botBadgeLabel: "Bot",
  botBadgeHelp: "Uma conta automatizada. Ela lê e envia mensagens aqui como um membro.",
  aiBadge: "IA",
  aiBadgeLabel: "Operado por uma IA",
  aiBadgeHelp: "Um modelo de IA opera este bot. O que o bot pode ler aqui pode ser enviado à empresa que executa o modelo. Um dono ou Admin do Espaço permitiu isso e pode interromper.",
  title: "Pessoas",
  addFriend: "Adicionar pessoa",
  friendInvite: "Convite de amigo",
  prepareFriendInvite: "Tentar de novo o convite de amigo",
  friendInviteUnavailable: "Não foi possível preparar o convite de amigo.",
  friendInvitePreparing: "Preparando convite de amigo…",
  showFriendInviteQr: "Mostrar código QR",
  search: "Buscar pessoas",
  searchResults: "Resultados da busca de pessoas",
  searchResultCount: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(count) === "one" ? "resultado" : "resultados"}`;
  },
  actions: "Ações",
  addUsingFriendInvite: "Adicionar com este convite",
  pending: "Pendente",
  accepted: "Amigos",
  incomingRequestCount: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(count) === "one" ? "solicitação recebida" : "solicitações recebidas"}`;
  },
  ignored: "Ignorados",
  blocked: "Bloqueados",
  accept: "Aceitar",
  ignore: "Ignorar",
  block: "Bloquear",
  blockEllipsis: "Bloquear…",
  message: "Mensagem",
  messagePerson: (name: string) => `Enviar mensagem para ${name}`,
  acceptPerson: (name: string) => `Aceitar ${name}`,
  blockPerson: (name: string) => `Bloquear ${name}`,
  moreActions: (name: string) => `Mais ações de ${name}`,
  blockContactTitle: "Bloquear pessoa",
  blockContactDetail: (name: string) =>
    `Bloquear ${name}? As solicitações e mensagens dessa pessoa serão recusadas. Em um Space compartilhado, ela ainda pode ver suas mensagens e ouvir você por meio de outros membros.`,
  blockContactBoundary:
    "Seu histórico de mensagens aqui continua.",
  unblock: "Desbloquear",
  blockMemberTitle: (name: string) => `Bloquear ${name}?`,
  blockMemberDetail:
    "As mensagens dessa pessoa ficam recolhidas, você não a ouve, e qualquer amizade termina. A pessoa não é avisada. Em um Space compartilhado, ela ainda pode ver suas mensagens e ouvir você por meio de outros membros.",
  blockMemberAlready: "Esta pessoa já está bloqueada.",
  unblockPerson: (name: string) => `Desbloquear ${name}`,
  unblockTitle: (name: string) => `Desbloquear ${name}?`,
  unblockDetail: "Vocês não voltam a ser amigos; você pode enviar uma nova solicitação.",
  unblockNotBlocked: "Esta pessoa não está mais bloqueada.",
  removeIgnored: "Remover",
  removeIgnoredPerson: (name: string) => `Remover solicitação de ${name}`,
  removeIgnoredTitle: "Remover esta solicitação?",
  removeIgnoredDetail: (name: string) => `${name} pode enviar uma nova solicitação depois.`,
  removeIgnoredGone: "Esta solicitação não está mais ignorada.",
  removeFriend: "Remover amigo",
  removeFriendTitle: (name: string) => `Remover ${name}?`,
  removeFriendDetail:
    "Vocês não serão mais amigos. Qualquer um de vocês pode enviar uma nova solicitação.",
  removeFriendNotFriend: "Essa pessoa não está mais na sua lista de amigos.",
  relationshipError: (code: string) =>
    commandErrorMessage("pt-BR", code, "people.relationshipError"),
  /** The collections' designed empty states (THEME2): a short title, one true line. */
  emptyAcceptedTitle: "Nenhum amigo ainda",
  emptyAcceptedDetail: "Compartilhe seu código de amigo ou adicione alguém com o código dessa pessoa.",
  /** Between your own code and the field for a friend's, on the empty friends list. */
  emptyAcceptedOr: "OU",
  emptyPendingTitle: "Nenhuma solicitação",
  emptyPendingDetail: "Solicitações de amizade que você envia ou recebe esperam aqui.",
  emptyIgnoredTitle: "Ninguém ignorado",
  emptyIgnoredDetail: "Solicitações que você ignora esperam aqui, fora do caminho.",
  emptyBlockedTitle: "Ninguém bloqueado",
  emptyBlockedDetail: "Pessoas que você bloqueia não podem enviar mensagens nem solicitações.",
  noSearchResults: "Nenhuma pessoa encontrada neste grupo.",
  profileRequiredForRequest:
    "Configure um perfil de conta antes de enviar uma solicitação de amizade.",
  requestNotice: {
    queued: {
      title: "Solicitação ainda não enviada",
      detail: "Ela sai quando você estiver on-line. Mantenha o Yappers aberto.",
    },
    retry_later: {
      title: "Essa pessoa não pode receber solicitações agora",
      detail: "O Yappers envia a sua de novo mais tarde.",
    },
  },
  sendRequest: "Enviar solicitação",
  requestSent: "Solicitação enviada",
  askForFriendCode: "Peça o código de amigo dessa pessoa",
  sendingRequest: "Enviando…",
  preparingRequest: "Preparando solicitação…",
  requestSources: {
    groupTitle: "Solicitações de amizade",
    withCode: "Pessoas que têm meu código",
    withCodeDescription: "Qualquer pessoa a quem você deu seu código, link ou QR.",
    fromSpaces: "Membros de Spaces que compartilhamos",
    fromSpacesDescription: "Qualquer pessoa em um dos seus Spaces.",
    loadFailed: "Não foi possível ler esta configuração.",
    saveFailed: "Essa mudança não foi salva.",
  },
  aboutLabel: "Sobre",
  zoomPhoto: "Ampliar foto do perfil",
  identity: {
    fieldLabel: "Conta",
    copyCode: (code: string) => `Código da conta ${code}, copiar o código completo`,
    fullCode: "Código completo",
    copied: "Código completo da conta copiado",
    copyFailed: "Não foi possível copiar o código da conta",
    hintsLabel: "O que você sabe",
    friend: "Seu amigo",
    blocked: "Você bloqueou",
    ownLink: "Seu link de convite",
    memberLink: "Link de convite de",
    unnamedLink: "Link de convite de um membro",
    sharedSpaces: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return plural.select(count) === "one" ? "Space compartilhado" : "Spaces compartilhados";
    },
    bannedBefore: "Banido aqui antes",
    removedBefore: "Removido daqui antes",
    noteLabel: "Nota da pessoa",
    notFriendLabel: (name: string) => `Conta diferente — mesmo nome do seu amigo ${name}`,
    sameNameMember: "Mesmo nome de um membro aqui",
  },
  contextEmpty: "Selecione uma pessoa para ver o perfil aqui.",
  contactState: (state: ContactSnapshot["state"]): string => {
    switch (state) {
      case "restoring":
        return "Aguardando verificação";
      case "pending":
        return "Pendente";
      case "accepted":
        return "Amigo";
      case "ignored":
        return "Ignorado";
      case "blocked":
        return "Bloqueado";
    }
  },
  error: (code: string): string => commandErrorMessage("pt-BR", code, "people.error"),
} as const;
