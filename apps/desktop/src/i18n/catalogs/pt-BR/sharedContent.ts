/**
 * The shared-content panel (test round 1, T23): the media, files and links of a direct
 * conversation or a Space channel, in a panel from the right of it. `scope` says which of the two
 * the panel sits in.
 */
type Kind = "media" | "files" | "links";
type Scope = "dm" | "channel" | "group";

export const sharedContentMessages = {
  // Opening and closing.
  open: "Mídia, arquivos e links compartilhados",
  title: "Conteúdo compartilhado",
  // Back leaves the panel for the column's own: a DM's profile, a channel's members.
  backToProfile: "Voltar ao perfil",
  backToChat: "Voltar à conversa",
  titleGroup: (name: string) => `Compartilhado em ${name}`,
  backToMembers: "Voltar aos membros",
  titleDm: (name: string) => `Compartilhado com ${name}`,
  titleChannel: (name: string) => `Compartilhado em #${name}`,

  // Tabs and search.
  tabsLabel: "Tipo de conteúdo compartilhado",
  media: "Mídia",
  files: "Arquivos",
  links: "Links",
  searchLabel: (kind: Kind) => (kind === "links" ? "Buscar links" : "Buscar nomes de arquivos"),
  searchPlaceholder: (kind: Kind) => (kind === "links" ? "Buscar links" : "Buscar nomes"),
  clearSearch: "Limpar busca",

  // The lists.
  listLabel: (kind: Kind) =>
    kind === "media" ? "Fotos e vídeos compartilhados" : kind === "files" ? "Arquivos compartilhados" : "Links compartilhados",
  loading: "Carregando conteúdo compartilhado…",
  errorTitle: "O conteúdo compartilhado não carregou",
  retry: "Tentar de novo",
  emptyTitle: (kind: Kind) =>
    kind === "media" ? "Nenhuma foto ou vídeo ainda" : kind === "files" ? "Nenhum arquivo ainda" : "Nenhum link ainda",
  emptyDetail: (kind: Kind, scope: Scope) => {
    const where = scope === "dm" ? "nesta conversa" : scope === "group" ? "neste grupo" : "neste canal";
    return kind === "media"
      ? `Fotos e vídeos compartilhados ${where} aparecem aqui.`
      : kind === "files"
        ? `Arquivos compartilhados ${where} aparecem aqui.`
        : `Links compartilhados ${where} aparecem aqui.`;
  },
  noMatch: (query: string) => `Nada corresponde a “${query}” no que já carregou.`,
  newerItems: "Itens mais recentes",
  keepLooking: "Continuar procurando",
  lookingOlder: "Procurando em mensagens mais antigas…",
  moreFailed: "A próxima parte não carregou.",
  end: (scope: Scope) =>
    scope === "dm" ? "Isso é tudo nesta conversa." : scope === "group" ? "Isso é tudo neste grupo." : "Isso é tudo neste canal.",

  // A row.
  showInChatFor: (name: string) => `Mostrar ${name} na conversa`,
  openFile: (name: string) => `Abrir ${name}`,
  downloadFile: (name: string) => `Baixar ${name}`,
  saveFile: (name: string) => `Salvar ${name}`,
  openLink: (url: string) => `Abrir link ${url}`,
  fromYou: "Você",
  onDevice: "Neste dispositivo",
  notOnDevice: "Não baixado",
  waiting: "Aguardando…",

  // Showing a message in the chat.
  jumpMissing: "Essa mensagem não está mais aqui.",
  jumpFailed: "Não foi possível abrir essa mensagem. Tente de novo.",
  jumpFurther: "Essa mensagem está mais atrás.",
  keepLoading: "Continuar carregando",
  // The conversation, after "Show in chat" opened an older stretch of it.
  viewingOlder: "Você está vendo mensagens mais antigas.",
  backToNewest: "Voltar às mais recentes",
} as const;
