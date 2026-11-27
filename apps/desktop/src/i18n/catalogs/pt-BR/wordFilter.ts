// A Space's word filter and its review queue (test round 1, T34; Discord's AutoMod is the model):
// Space settings > Moderation (the rule editor and the queue of held messages), the note a held message
// wears in the timeline, and what the composer says before a send. The words never promise more than
// the filter keeps: every member's Hub applies the same signed list, but a modified app can still
// read a held message on its own device.

/** "1 word", "12 words". */
function words(count: number): string {
  const plural = new Intl.PluralRules("pt-BR");
  return `${count} ${plural.select(count) === "one" ? "palavra" : "palavras"}`;
}

export const wordFilterMessages = {
  // Space settings > Moderation.
  section: {
    filterTitle: "Filtro de palavras",
    filterLead:
      "Mascare, retenha ou bloqueie palavras neste Space.",
    honesty:
      "Um app modificado ainda pode ler mensagens retidas.",
    loading: "Carregando o filtro de palavras",
    loadFailedTitle: "Não foi possível carregar o filtro",
    noPermission: "Mudar o filtro de palavras exige a permissão Moderar mensagens.",

    addLabel: "Adicionar palavras",
    addPlaceholder: "spam, spam*",
    addHint:
      "Separe com vírgulas. Termine com * para corresponder a prefixos: spam* pega spammer.",
    addAction: "Adicionar",
    actionLabel: "Quando uma mensagem tiver uma",
    actions: {
      mask: "Mascarar",
      hold: "Reter para revisão",
      block: "Bloquear",
    },
    actionHints: {
      mask: "Mostra *** no lugar da palavra, em todas as mensagens.",
      hold: "Oculta de todos, menos do autor e dos moderadores, até ser aprovada.",
      block: "Retém, e o app de quem enviou se recusa a enviar.",
    },
    entryProblem: (problem: string, label = ""): string => {
      switch (problem) {
        case "empty":
          return "Digite uma palavra primeiro.";
        case "star":
          return "Só um * no final é permitido, como em spam*.";
        case "too_long":
          return "Longa demais: mantenha as palavras curtas.";
        case "control":
          return "Remova quebras de linha e caracteres especiais.";
        case "no_letter":
          return "Uma palavra precisa de pelo menos uma letra ou um dígito.";
        case "duplicate":
          return `"${label}" já está na lista.`;
        case "limit":
          return "A lista está cheia: no máximo 1.000 palavras.";
        default:
          return "Não é possível adicionar essa palavra.";
      }
    },
    added: (count: number): string => `Adicionadas ${words(count)}.`,
    groupTitle: (action: "mask" | "hold" | "block", count: number): string => {
      const name = action === "mask" ? "Mascaradas" : action === "hold" ? "Retidas para revisão" : "Bloqueadas";
      return `${name} (${count})`;
    },
    noEntries: "Nenhuma palavra ainda. Adicione acima ou ative uma lista integrada.",
    removeEntry: (label: string): string => `Remover ${label}`,
    prefixEntry: (label: string): string => `${label}, todas as palavras que começam assim`,

    presetsTitle: "Listas integradas",
    presetsLead:
      "Listas comuns de palavrões. As palavras delas ficam ocultas.",
    presetNames: { english: "Lista em inglês", turkish: "Lista em turco" },
    presetOff: "Desativada",

    holdDaysLabel: "Mensagens retidas esperam",
    holdDaysUnit: "dias",
    holdDaysHint:
      "Mensagens retidas não aprovadas são excluídas depois desta quantidade de dias.",
    holdDaysRange: "Entre 1 e 90 dias.",
    holdDaysDecrement: "Um dia a menos",
    holdDaysIncrement: "Um dia a mais",

    limits: (count: number, max: number, bytes: number): string =>
      `${count} de ${max.toLocaleString("pt-BR")} palavras. Cada palavra tem no máximo ${bytes} bytes.`,
    save: "Salvar filtro de palavras",
    revert: "Desfazer mudanças",
    saved: "Filtro de palavras salvo.",
    nothingChanged: "Nada foi alterado.",
    saveFailed: "Não foi possível salvar o filtro de palavras.",
    changedElsewhereTitle: "Filtro alterado em outro lugar",
    changedElsewhere:
      "Outro moderador salvou mudanças. Recarregue para vê-las; as suas serão perdidas.",
    reload: "Recarregar",
    saveConfirmTitle: "Salvar o filtro de palavras?",
    saveConfirmDetail: (removedWords: number, offLists: number): string => {
      const plural = new Intl.PluralRules("pt-BR");
      const parts: string[] = [];
      if (removedWords > 0) parts.push(words(removedWords));
      if (offLists > 0) parts.push(plural.select(offLists) === "one" ? `${offLists} lista integrada` : `${offLists} listas integradas`);
      return `Isto deixa de filtrar ${parts.join(" e ")} para todos neste Space.`;
    },
    saveOverwriteDetail:
      "Outro moderador mudou o filtro nesse meio-tempo. Salvar substitui as mudanças dessa pessoa.",
    saveConfirmAction: "Salvar",
    saveChanged: "O filtro de palavras mudou enquanto você decidia. Nada foi salvo.",

    // The queue of held messages.
    queueTitle: "Mensagens retidas",
    queueLead:
      "Mensagens retidas esperam aqui, visíveis apenas para o autor e os moderadores.",
    queueEmpty: "Nada aguardando revisão.",
    queueLoading: "Carregando mensagens retidas",
    queueFailedTitle: "Não foi possível carregar as mensagens retidas",
    queueRefresh: "Atualizar",
    queueTruncated: "Mostrando as 200 mais recentes.",
    queueChannel: (name: string): string => `#${name}`,
    queueUnknownChannel: "um canal que você não pode ver",
    queueMatched: (entries: string): string => `Correspondência: ${entries}`,
    queueReasons: (reasons: string): string => `Retido por: ${reasons}`,
    reasons: {
      link: "links",
      mentions: "menções",
      repeat: "texto repetido",
      rate: "ritmo de mensagens",
    },
    queueNotReadable: "Esta mensagem ainda não pode ser lida neste dispositivo.",
    queueCount: (count: number): string => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "mensagem" : "mensagens"}`;
    },
    approve: "Aprovar",
    approveLabel: (author: string): string => `Aprovar a mensagem de ${author}`,
    deleteHeld: "Excluir",
    deleteLabel: (author: string): string => `Excluir a mensagem de ${author}`,
    approveGone: "Essa mensagem não está mais aguardando revisão.",
    approveFailed: "Não foi possível aprovar a mensagem.",
    deleteFailed: "Não foi possível excluir a mensagem.",
    deleteConfirmTitle: "Excluir esta mensagem retida?",
    deleteConfirmDetail:
      "Ela é excluída para todos, inclusive o autor. Isso não pode ser desfeito.",
    deleteConfirmAction: "Excluir mensagem",
    deleteGone: "Essa mensagem já sumiu.",
    approved: "Mensagem aprovada.",
    deleted: "Mensagem excluída.",
    selectAll: "Selecionar tudo",
    selectRow: (author: string): string => `Selecionar a mensagem de ${author}`,
    selectedCount: (count: number): string => `${count} selecionadas`,
    approveSelected: "Aprovar selecionadas",
    deleteSelected: "Excluir selecionadas",
    approvedMany: (count: number): string => {
      const plural = new Intl.PluralRules("pt-BR");
      return plural.select(count) === "one" ? `${count} mensagem aprovada.` : `${count} mensagens aprovadas.`;
    },
    approveManyPartial: (done: number, failed: number): string =>
      `${done} aprovadas, ${failed} não puderam ser aprovadas.`,
    deletedMany: (count: number): string => {
      const plural = new Intl.PluralRules("pt-BR");
      return plural.select(count) === "one" ? `${count} mensagem excluída.` : `${count} mensagens excluídas.`;
    },
    deleteManyPartial: (done: number, failed: number): string =>
      `${done} excluídas, ${failed} não puderam ser excluídas.`,
    deleteManyConfirmTitle: (count: number): string => {
      const plural = new Intl.PluralRules("pt-BR");
      return plural.select(count) === "one" ? "Excluir 1 mensagem retida?" : `Excluir ${count} mensagens retidas?`;
    },
    deleteManyConfirmAction: (count: number): string => {
      const plural = new Intl.PluralRules("pt-BR");
      return plural.select(count) === "one" ? "Excluir 1 mensagem" : `Excluir ${count} mensagens`;
    },
    heldNotice: (count: number): string => {
      const plural = new Intl.PluralRules("pt-BR");
      return plural.select(count) === "one" ? `${count} mensagem retida` : `${count} mensagens retidas`;
    },
    heldNoticeReview: "Revisar",
    heldMenuEntry: (count: number): string => `Mensagens retidas (${count})`,

    timeLeft: (unit: "days" | "hours" | "minutes" | "soon" | "expired", count: number): string => {
      const plural = new Intl.PluralRules("pt-BR");
      const one = plural.select(count) === "one";
      switch (unit) {
        case "days":
          return one ? "1 dia restante" : `${count} dias restantes`;
        case "hours":
          return one ? "1 hora restante" : `${count} horas restantes`;
        case "minutes":
          return one ? "1 minuto restante" : `${count} minutos restantes`;
        case "soon":
          return "Menos de um minuto restante";
        case "expired":
          return "Expirou";
      }
    },
  },

  // The note under a held message in the timeline.
  note: {
    waiting: "Aguardando revisão",
    forAuthor: "Só você e os moderadores podem vê-la até alguém aprová-la.",
    forModerator: "Só o autor e os moderadores podem vê-la até alguém aprová-la.",
    matched: (entries: string): string => `Correspondência: ${entries}`,
    approve: "Aprovar",
    deleteHeld: "Excluir",
  },

  // The composer, before a send.
  composer: {
    blocked: (entries: string): string =>
      `Este Space não permite: ${entries}. Mude a mensagem para enviá-la.`,
    heldTitle: "Aguardando revisão",
    held: (entries: string): string =>
      `Um moderador precisa aprová-la antes que os outros a vejam. Ela contém: ${entries}.`,
  },
} as const;
