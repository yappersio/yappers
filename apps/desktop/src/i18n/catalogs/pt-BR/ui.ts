// Catalog of the shared primitives (design-system 6.5): accessible names and
// templates every primitive shares ("Show password", "Increase", "n
// results"), fed to components as props -- components never import this
// catalog themselves, callers do. Owned by P1B. Component-specific and
// feature-specific strings stay in their own feature catalogs or, for a
// gallery page's own fixture copy, live locally in that gallery file.

export const uiMessages = {
  field: {
    optional: "Opcional",
  },
  secretField: {
    reveal: "Mostrar palavras",
  },
  numberField: {
    decrement: "Diminuir",
    increment: "Aumentar",
    range: (min: number, max: number) => `Entre ${min} e ${max}`,
  },
  searchField: {
    clear: "Limpar busca",
    resultCount: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "resultado" : "resultados"}`;
    },
  },
  copyField: {
    copy: "Copiar",
    copied: "Copiado",
    failed: "Não foi possível copiar. Selecione o texto e copie.",
  },
  tabs: {
    close: (label: string) => `Fechar ${label}`,
  },
  shortcutRecorder: {
    record: "Mudar atalho",
    listening: "Pressione uma tecla ou combinação. Esc cancela.",
    clear: "Limpar atalho",
    reserved: "Essa combinação é reservada.",
  },
  disclosure: {
    expand: "Expandir",
    collapse: "Recolher",
  },
  divider: {
    today: "Hoje",
  },
  toolbar: {
    messageActions: "Ações da mensagem",
  },
} as const;
