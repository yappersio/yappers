// A Space's word filter and its review queue (test round 1, T34; Discord's AutoMod is the model):
// Space settings > Moderation (the rule editor and the queue of held messages), the note a held message
// wears in the timeline, and what the composer says before a send. The words never promise more than
// the filter keeps: every member's Hub applies the same signed list, but a modified app can still
// read a held message on its own device.

/** "1 word", "12 words". */
function words(count: number): string {
  const rules = new Intl.PluralRules("es-ES");
  return rules.select(count) === "one" ? "1 palabra" : `${count} palabras`;
}

export const wordFilterMessages = {
  // Space settings > Moderation.
  section: {
    filterTitle: "Filtro de palabras",
    filterLead:
      "Enmascara, retiene o bloquea palabras en este Space.",
    honesty:
      "Una app modificada aún puede leer los mensajes retenidos.",
    loading: "Cargando el filtro de palabras",
    loadFailedTitle: "No se pudo cargar el filtro",
    noPermission: "Cambiar el filtro de palabras necesita el permiso Moderar mensajes.",

    addLabel: "Añadir palabras",
    addPlaceholder: "spam, spam*",
    addHint:
      "Separa con comas. Termina con * para coincidir con prefijos: spam* atrapa spammer.",
    addAction: "Añadir",
    actionLabel: "Cuando un mensaje tenga una",
    actions: {
      mask: "Enmascarar",
      hold: "Retener para revisión",
      block: "Bloquear",
    },
    actionHints: {
      mask: "Muestra *** en lugar de la palabra, en todos los mensajes.",
      hold: "Lo oculta para todos menos el autor y los moderadores hasta que se apruebe.",
      block: "Lo retiene, y la app de quien lo envía se niega a enviarlo.",
    },
    entryProblem: (problem: string, label = ""): string => {
      switch (problem) {
        case "empty":
          return "Escribe primero una palabra.";
        case "star":
          return "Solo se permite un * final, como en spam*.";
        case "too_long":
          return "Demasiado larga: mantén las palabras cortas.";
        case "control":
          return "Quita los saltos de línea y los caracteres especiales.";
        case "no_letter":
          return "Una palabra necesita al menos una letra o un número.";
        case "duplicate":
          return `"${label}" ya está en la lista.`;
        case "limit":
          return "La lista está llena: como máximo 1.000 palabras.";
        default:
          return "Esa palabra no se puede añadir.";
      }
    },
    added: (count: number): string => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? "Se añadió 1 palabra." : `Se añadieron ${count} palabras.`;
    },
    groupTitle: (action: "mask" | "hold" | "block", count: number): string => {
      const name = action === "mask" ? "Enmascaradas" : action === "hold" ? "Retenidas para revisión" : "Bloqueadas";
      return `${name} (${count})`;
    },
    noEntries: "Aún no hay palabras. Añade algunas arriba o activa una lista integrada.",
    removeEntry: (label: string): string => `Quitar ${label}`,
    prefixEntry: (label: string): string => `${label}, cada palabra que empiece por ella`,

    presetsTitle: "Listas integradas",
    presetsLead:
      "Listas de tacos habituales. Sus palabras permanecen ocultas.",
    presetNames: { english: "Lista en inglés", turkish: "Lista en turco" },
    presetOff: "Desactivada",

    holdDaysLabel: "Los mensajes retenidos esperan",
    holdDaysUnit: "días",
    holdDaysHint:
      "Los mensajes retenidos sin aprobar se borran tras estos días.",
    holdDaysRange: "Entre 1 y 90 días.",
    holdDaysDecrement: "Un día menos",
    holdDaysIncrement: "Un día más",

    limits: (count: number, max: number, bytes: number): string =>
      `${count} de ${max.toLocaleString("es-ES")} palabras. Cada palabra ocupa como máximo ${bytes} bytes.`,
    save: "Guardar filtro de palabras",
    revert: "Deshacer cambios",
    saved: "Filtro de palabras guardado.",
    nothingChanged: "No se cambió nada.",
    saveFailed: "No se pudo guardar el filtro de palabras.",
    changedElsewhereTitle: "El filtro cambió en otro sitio",
    changedElsewhere:
      "Otro moderador guardó cambios. Recarga para verlos; los tuyos se perderán.",
    reload: "Recargar",
    saveConfirmTitle: "¿Guardar el filtro de palabras?",
    saveConfirmDetail: (removedWords: number, offLists: number): string => {
      const parts: string[] = [];
      if (removedWords > 0) parts.push(words(removedWords));
      if (offLists > 0) {
        const rules = new Intl.PluralRules("es-ES");
        parts.push(rules.select(offLists) === "one" ? "1 lista integrada" : `${offLists} listas integradas`);
      }
      return `Esto dejará de filtrarse para todos en este Space: ${parts.join(" y ")}.`;
    },
    saveOverwriteDetail:
      "Otro moderador lo cambió mientras tanto. Guardar reemplaza sus cambios.",
    saveConfirmAction: "Guardar",
    saveChanged: "El filtro de palabras cambió mientras decidías. No se guardó nada.",

    // The queue of held messages.
    queueTitle: "Mensajes retenidos",
    queueLead:
      "Los mensajes retenidos esperan aquí, visibles solo para el autor y los moderadores.",
    queueEmpty: "No hay nada esperando revisión.",
    queueLoading: "Cargando mensajes retenidos",
    queueFailedTitle: "No se pudieron cargar los mensajes retenidos",
    queueRefresh: "Actualizar",
    queueTruncated: "Se muestran los 200 más recientes.",
    queueChannel: (name: string): string => `#${name}`,
    queueUnknownChannel: "un canal que no puedes ver",
    queueMatched: (entries: string): string => `Coincide: ${entries}`,
    queueReasons: (reasons: string): string => `Retenido por: ${reasons}`,
    reasons: {
      link: "enlaces",
      mentions: "menciones",
      repeat: "texto repetido",
      rate: "ritmo de mensajes",
    },
    queueNotReadable: "Este mensaje aún no se puede leer en este dispositivo.",
    queueCount: (count: number): string => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? "1 mensaje" : `${count} mensajes`;
    },
    approve: "Aprobar",
    approveLabel: (author: string): string => `Aprobar el mensaje de ${author}`,
    deleteHeld: "Eliminar",
    deleteLabel: (author: string): string => `Eliminar el mensaje de ${author}`,
    approveGone: "Ese mensaje ya no espera revisión.",
    approveFailed: "No se pudo aprobar el mensaje.",
    deleteFailed: "No se pudo eliminar el mensaje.",
    deleteConfirmTitle: "¿Eliminar este mensaje retenido?",
    deleteConfirmDetail:
      "Se elimina para todos, incluido su autor. No se puede deshacer.",
    deleteConfirmAction: "Eliminar mensaje",
    deleteGone: "Ese mensaje ya no está.",
    approved: "Mensaje aprobado.",
    deleted: "Mensaje eliminado.",
    selectAll: "Seleccionar todo",
    selectRow: (author: string): string => `Seleccionar el mensaje de ${author}`,
    selectedCount: (count: number): string => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? "1 seleccionado" : `${count} seleccionados`;
    },
    approveSelected: "Aprobar seleccionados",
    deleteSelected: "Eliminar seleccionados",
    approvedMany: (count: number): string => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? "1 mensaje aprobado." : `${count} mensajes aprobados.`;
    },
    approveManyPartial: (done: number, failed: number): string =>
      `Aprobados: ${done}; no se pudieron aprobar: ${failed}.`,
    deletedMany: (count: number): string => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? "1 mensaje eliminado." : `${count} mensajes eliminados.`;
    },
    deleteManyPartial: (done: number, failed: number): string =>
      `Eliminados: ${done}; no se pudieron eliminar: ${failed}.`,
    deleteManyConfirmTitle: (count: number): string => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one"
        ? "¿Eliminar 1 mensaje retenido?"
        : `¿Eliminar ${count} mensajes retenidos?`;
    },
    deleteManyConfirmAction: (count: number): string => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? "Eliminar 1 mensaje" : `Eliminar ${count} mensajes`;
    },
    heldNotice: (count: number): string => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? "1 mensaje retenido" : `${count} mensajes retenidos`;
    },
    heldNoticeReview: "Revisar",
    heldMenuEntry: (count: number): string => `Mensajes retenidos (${count})`,

    timeLeft: (unit: "days" | "hours" | "minutes" | "soon" | "expired", count: number): string => {
      const rules = new Intl.PluralRules("es-ES");
      switch (unit) {
        case "days":
          return rules.select(count) === "one" ? "Queda 1 día" : `Quedan ${count} días`;
        case "hours":
          return rules.select(count) === "one" ? "Queda 1 hora" : `Quedan ${count} horas`;
        case "minutes":
          return rules.select(count) === "one" ? "Queda 1 minuto" : `Quedan ${count} minutos`;
        case "soon":
          return "Queda menos de un minuto";
        case "expired":
          return "Caducado";
      }
    },
  },

  // The note under a held message in the timeline.
  note: {
    waiting: "Esperando revisión",
    forAuthor: "Solo tú y los moderadores pueden verlo hasta que alguien lo apruebe.",
    forModerator: "Solo su autor y los moderadores pueden verlo hasta que alguien lo apruebe.",
    matched: (entries: string): string => `Coincide: ${entries}`,
    approve: "Aprobar",
    deleteHeld: "Eliminar",
  },

  // The composer, before a send.
  composer: {
    blocked: (entries: string): string =>
      `Este Space no permite: ${entries}. Cambia el mensaje para enviarlo.`,
    heldTitle: "Esperando revisión",
    held: (entries: string): string =>
      `Un moderador tiene que aprobarlo antes de que otros lo vean. Contiene: ${entries}.`,
  },
} as const;
