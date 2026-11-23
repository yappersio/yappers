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
    reveal: "Mostrar palabras",
  },
  numberField: {
    decrement: "Disminuir",
    increment: "Aumentar",
    range: (min: number, max: number) => `Entre ${min} y ${max}`,
  },
  searchField: {
    clear: "Limpiar búsqueda",
    resultCount: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? "1 resultado" : `${count} resultados`;
    },
  },
  copyField: {
    copy: "Copiar",
    copied: "Copiado",
    failed: "No se pudo copiar. Selecciona el texto y cópialo.",
  },
  tabs: {
    close: (label: string) => `Cerrar ${label}`,
  },
  shortcutRecorder: {
    record: "Cambiar atajo",
    listening: "Pulsa una tecla o combinación. Esc cancela.",
    clear: "Borrar atajo",
    reserved: "Esa combinación está reservada.",
  },
  disclosure: {
    expand: "Expandir",
    collapse: "Contraer",
  },
  divider: {
    today: "Hoy",
  },
  toolbar: {
    messageActions: "Acciones del mensaje",
  },
} as const;
