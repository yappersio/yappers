/** Threads and forum channels (docs/design/threads.md). */
type AgoUnit = "m" | "h" | "d";

export const threadsMessages = {
  createThread: "Criar tópico",
  openThread: "Abrir tópico",
  threadReplies: (count: number): string => (count === 1 ? "1 resposta" : `${count} respostas`),
  threadNoReplies: "Ainda sem respostas",
  threadLastReply: (count: number, ago: string): string =>
    `${count === 1 ? "1 resposta" : `${count} respostas`} · última resposta ${ago}`,
  threadSummaryLabel: (title: string): string => `Abrir tópico: ${title}`,
  threadStarted: "iniciou um tópico",
  threadSeparator: " · ",
  threadSeeAll: "Ver todos os tópicos",
  threadAgoNow: "agora",
  threadAgo: (count: number, unit: AgoUnit): string =>
    `${count} ${unit === "m" ? "min" : unit === "h" ? "h" : "d"}`,
  threadMediaPreview: "Enviou um anexo",

  threadsTitle: "Tópicos",
  threadsOpen: "Tópicos",
  threadsTabsLabel: "Estado do tópico",
  threadsTabActive: "Ativos",
  threadsTabArchived: "Arquivados",
  threadsEmptyActive: "Nenhum tópico ativo. Comece um para conversar com calma.",
  threadsEmptyArchived: "Nada arquivado ainda.",
  threadsLoading: "Carregando tópicos…",
  threadsErrorTitle: "Os tópicos não carregaram",
  threadsRetry: "Tentar de novo",
  threadsListLabel: (channelName: string): string => `Tópicos em ${channelName}`,
  newThread: "Novo tópico",
  threadUnread: (count: number): string =>
    count === 1 ? "1 mensagem não lida" : `${count} mensagens não lidas`,
  threadBadgeLocked: "Bloqueado",
  threadBadgeHidden: "Oculto",
  threadBadgeFollowing: "Seguindo",
  threadUnhideAction: "Mostrar",

  sidebarThreadLabel: (title: string): string => `Tópico: ${title}`,
  sidebarMoreThreads: (count: number): string => (count === 1 ? "mais 1 tópico" : `mais ${count} tópicos`),

  threadPanelTitle: "Tópico",
  threadClose: "Fechar tópico",
  threadOpenFull: "Abrir em tamanho total",
  threadBackToChannel: "Voltar ao canal",
  threadActions: "Ações do tópico",
  threadJoin: "Entrar",
  threadLeave: "Sair",
  threadRename: "Renomear tópico",
  threadArchive: "Arquivar tópico",
  threadUnarchive: "Desarquivar",
  threadLock: "Bloquear tópico",
  threadUnlock: "Desbloquear tópico",
  threadHide: "Ocultar tópico",
  threadUnhide: "Mostrar tópico",
  threadHideForMe: "Ocultar para mim",
  threadAutoArchive: "Arquivar automaticamente",
  threadAutoArchiveOption: (value: "1h" | "24h" | "3d" | "1w"): string => {
    switch (value) {
      case "1h":
        return "Após 1 hora";
      case "24h":
        return "Após 24 horas";
      case "3d":
        return "Após 3 dias";
      case "1w":
        return "Após 1 semana";
    }
  },
  threadsHeaderUnread: "Mensagens não lidas em tópicos que você segue",
  threadStartedFrom: "Começou nesta mensagem",
  threadPostLabel: "Publicação original",
  threadEmpty: "Ainda sem respostas. Diga algo.",
  threadLoading: "Carregando tópico…",
  threadErrorTitle: "O tópico não carregou",
  threadGone: "Este tópico não está mais disponível.",
  threadArchivedNotice: "Este tópico está arquivado.",
  threadLockedNotice: "Este tópico está bloqueado.",
  threadNoReplyAccess: "Você não pode responder neste tópico.",
  threadComposerPlaceholder: (title: string): string => `Responder em ${title}`,
  threadTimelineLabel: (title: string): string => `Mensagens em ${title}`,

  threadCreateTitle: "Criar tópico",
  threadRenameTitle: "Renomear tópico",
  threadNameLabel: "Nome do tópico",
  threadCreateSubmit: "Criar",
  threadRenameSubmit: "Salvar",
  threadNameRequired: "Dê um nome ao tópico.",
  threadFirstMessageLabel: "Primeira mensagem",

  threadHideConfirmTitle: "Ocultar este tópico para todos?",
  threadHideConfirmDetail: "Os membros deixam de vê-lo. Moderadores podem mostrá-lo de novo.",
  threadHideConfirm: "Ocultar tópico",
  threadHiddenForMe: "Tópico oculto para você",
  threadUndo: "Desfazer",
  threadActionFailed: "Isso não funcionou",

  forumPostsLabel: (channelName: string): string => `Publicações em ${channelName}`,
  forumNewPost: "Nova publicação",
  forumSortLabel: "Ordenar publicações",
  forumSortActivity: "Atividade recente",
  forumSortCreated: "Mais novas primeiro",
  forumTagFilterLabel: "Filtrar por etiqueta",
  forumAllTags: "Todas",
  forumEmpty: "Ainda sem publicações. Faça a primeira.",
  forumNoMatch: "Nenhuma publicação com esta etiqueta.",
  forumLoading: "Carregando publicações…",
  forumErrorTitle: "As publicações não carregaram",
  forumPostBy: (author: string): string => `por ${author}`,
  forumPostLabel: (title: string): string => `Abrir publicação: ${title}`,
  forumLastActivity: (ago: string): string => `atividade: ${ago}`,
  forumUnknownTag: "Etiqueta",

  forumPostDialogTitle: "Nova publicação",
  forumPostTitleLabel: "Título",
  forumPostBodyLabel: "Publicação",
  forumPostTagsLabel: "Etiquetas",
  forumPostTagsHint: (max: number): string => `Escolha até ${max}.`,
  forumPostTagRequired: "Escolha pelo menos uma etiqueta.",
  forumPostTitleRequired: "Dê um título à publicação.",
  forumPostBodyRequired: "Escreva algo primeiro.",
  forumPostSubmit: "Publicar",

  forumTagsTab: "Etiquetas",
  forumTagsHeading: "Etiquetas de publicação",
  forumTagsHint: "Etiquetas ajudam a achar publicações. Até 20.",
  forumTagsLoading: "Carregando etiquetas…",
  forumTagsErrorTitle: "As etiquetas não carregaram",
  forumTagNameLabel: "Nome da etiqueta",
  forumTagEmojiLabel: "Emoji",
  forumTagAdd: "Adicionar etiqueta",
  forumTagRemove: (name: string): string => `Remover etiqueta ${name}`,
  forumTagsRequire: "Toda publicação precisa de uma etiqueta",
  forumTagsSave: "Salvar etiquetas",
  forumTagsSaved: "Etiquetas salvas",
  forumTagsEmpty: "Ainda sem etiquetas.",
} as const;
