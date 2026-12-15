/**
 * Writing a message (test round 1, wave 4, the composer lane): the "Replying to" strip and the Reply
 * actions (T20), the @mention list (T22), pasted and dropped files and a long text sent as a file
 * (X4), and the emoji picker (B4). The Space and direct-message composers share all of it. The
 * refusals of a paste or a drop (`space_attachment_paste_too_large` and the others) are the file
 * errors' own, in `scopedSpaces.errorMessage`.
 */
const EMOJI_CATEGORY_LABELS: Readonly<Record<string, string>> = {
  "smileys-emotion": "Carinhas e emoções", "people-body": "Pessoas e corpo",
  component: "Componentes", "animals-nature": "Animais e natureza", "food-drink": "Comida e bebida",
  "travel-places": "Viagem e lugares", activities: "Atividades", objects: "Objetos",
  symbols: "Símbolos", flags: "Bandeiras",
};

export const composerMessages = {
  // A reply (T20).
  reply: "Responder",
  replyingTo: (name: string) => `Respondendo a ${name}`,
  replyingToSelf: "Respondendo a você",
  replyAttachment: "Anexo",
  cancelReply: "Cancelar resposta",
  replyKeyEscape: "Esc",
  replyHintCancel: "para cancelar",
  /** Read out when a reply begins. */
  replyStarted: (name: string) => `Respondendo a ${name}. Digite sua resposta.`,
  replyStartedToSelf: "Respondendo a você. Digite sua resposta.",
  /** A reply asked for while an edit with unsaved changes is open. */
  replyDropsEditTitle: "Descartar suas mudanças?",
  replyDropsEditDescription:
    "Responder fecha a edição e descarta suas mudanças.",
  replyDropsEditConfirm: "Descartar e responder",

  // Discarding a message that failed to send (the last UI step).
  discardSendTitle: "Descartar esta mensagem?",
  discardSendDetail:
    "Ela não foi enviada e não tem outra cópia. Isso não pode ser desfeito.",
  discardSendConfirm: "Descartar mensagem",
  discardSendFailed: "Não foi possível descartar. Tente descartar esta mensagem de novo.",
  discardSendPending: "Descartando mensagem…",
  discardSendRetry: "Tentar descartar de novo",
  discardSendChanged: "Essa mensagem mudou enquanto você decidia.",

  // Mentions (T22).
  mentionListLabel: "Pessoas que você pode mencionar",
  channelListLabel: "Canais que você pode mencionar",
  mentionOnline: "On-line",
  emojiSuggestionLabel: "Sugestões de emoji",

  // Kept sends this version cannot read, offered for discard when they fill the device's waiting
  // messages (`composer/unreadableSends.ts`).
  unreadableSends: {
    title: (count: number) =>
      count === 1 ? "1 mensagem salva não pode ser lida por esta versão" : `${count} mensagens salvas não podem ser lidas por esta versão`,
    description: "Elas ocupam o espaço onde novas mensagens ficam guardadas até serem enviadas. Descarte-as para enviar a sua.",
    discard: "Descartar",
    discarded: "Espaço liberado. Envie sua mensagem de novo.",
    discardFailed: "Não foi possível descartá-las. Tente de novo.",
  },

  // Files that are pasted or dropped (X4, B4).
  attachmentWaiting: "Tente de novo ou descarte a mensagem com falha anterior primeiro. Seus arquivos e sua legenda ainda estão aqui.",
  preparingFile: "Preparando arquivo",
  filesBusy: "Outra ação de arquivo ainda está em andamento. Tente de novo em um instante.",
  // A file whose author, location or dates could not be removed before sending.
  unstrippedAttachments: {
    title: "Não é possível remover os detalhes deste arquivo. Enviar como está?",
    description: (names: string) => `Detalhes em ${names} ainda podem mostrar quem criou, de onde veio e quando.`,
    confirmLabel: "Enviar como está",
  },
  // The hidden "/send-diags" (test 0.0.1 #68): the diagnostics and the log as one file in the tray.
  sendDiagnostics: {
    title: "Adicionar seus diagnósticos a esta conversa?",
    description: "O relatório do app e o log recente entram na mensagem como um arquivo. Chaves e texto de mensagens nunca estão nele.",
    confirmLabel: "Adicionar arquivo",
  },
  // The hidden "/perf-diags" (test 0.0.1, m6): a timed tour of every look, its report in the tray.
  perfDiagnostics: {
    title: "Medir a fluidez dos movimentos do app?",
    description: "Por cerca de dois minutos, o app percorre todos os visuais e suas páginas principais sozinho e depois adiciona um relatório a esta conversa. Ele não contém nomes nem mensagens.",
    confirmLabel: "Iniciar",
    progressTitle: "Medindo",
    cancel: "Parar",
    cancelled: "Medição interrompida",
    saved: "Relatório salvo",
    failed: "Não foi possível concluir a medição",
  },
  filesNotWhileEditing: "Não é possível adicionar arquivos enquanto você edita uma mensagem.",
  dropTitle: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return plural.select(count) === "one"
      ? "Solte o arquivo para adicioná-lo à sua mensagem"
      : `Solte ${count} arquivos para adicioná-los à sua mensagem`;
  },
  dropHint: (max: number) => `Uma mensagem pode levar até ${max} arquivos`,

  // A long text pasted into the composer.
  longTextTitle: "Enviar isto como arquivo?",
  longTextDescription: (characters: string) =>
    `Sua mensagem teria ${characters} caracteres.`,
  longTextDescriptionOverLimit: (characters: string, limit: string) =>
    `São ${characters} caracteres, acima do limite de ${limit}. Envie como arquivo.`,
  /** A message limit as a phrase, for the prompt that says a text is over it. */
  limitCharacters: (count: string) => `${count} caracteres`,
  longTextPreviewLabel: "Início do texto",
  sendAsFile: "Enviar como mensagem.txt",
  keepAsText: "Manter como texto",
  dontPaste: "Não colar",

  // The emoji picker (B4).
  emojiButton: "Emoji",
  emojiPickerLabel: "Seletor de emoji",
  emojiSearchLabel: "Buscar emoji",
  emojiSearchPlaceholder: "Buscar emoji",
  emojiClearSearch: "Limpar a busca",
  emojiRecent: "Usados recentemente",
  emojiAll: "Todos os emojis",
  emojiResults: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(count) === "one" ? "emoji" : "emojis"}`;
  },
  emojiNone: "Nenhum emoji corresponde.",
  emojiLoading: "Carregando emojis\u2026",
  emojiLoadFailed: "Não foi possível carregar os emojis.",
  emojiRetry: "Tentar carregar emojis de novo",
  emojiCategories: "Categorias de emoji",
  emojiCategoryLabel: (key: string) => EMOJI_CATEGORY_LABELS[key] ?? key,
  emojiTone: "Tom de pele",
  emojiToneLabels: ["Tom padrão", "Pele clara", "Pele morena clara", "Pele morena",
    "Pele morena escura", "Pele escura"] as const,
  emojiVariantsTitle: (name: string) => `Variações de ${name}`,
  emojiBack: "Voltar aos emojis",
  pickEmoji: (name: string) => `Adicionar ${name}`,
} as const;
