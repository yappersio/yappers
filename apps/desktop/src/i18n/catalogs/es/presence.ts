// Presence and typing (test round 1, T29d and T29e): the typing line above a
// Space channel's composer, and this device's two choices in Settings >
// Privacy. Both choices apply to this device only (ADR 0055 decisions 64 and
// 67), which the words say wherever they could be read the other way.

export const presenceMessages = {
  /**
   * The typing line is assembled around the names, which it draws bold:
   * `<name>` + `one`, `<name>` + `and` + `<name>` + `two`, or `<name>` + `comma` + `<name>` + `and` +
   * `<name>` + `two`; more than three typers are not named.
   */
  typing: {
    one: " está escribiendo…",
    comma: ", ",
    and: " y ",
    two: " están escribiendo…",
    several: "Varias personas están escribiendo…",
  },
  settings: {
    groupTitle: "Presencia y escritura",
    groupDescription: "Solo este dispositivo.",
    shareStatus: "Mostrar cuándo estoy en línea",
    shareStatusDescription:
      "Los miembros del Space ven cuándo estás en línea y cuándo te vieron por última vez.",
    typingIndicators: "Indicadores de escritura",
    typingIndicatorsDescription:
      "Ver cuándo escriben los demás y dejar que te vean a ti.",
    hiddenNote:
      "Las personas conectadas directamente aún pueden saber que estás en línea.",
    loadFailedTitle: "No se pudieron cargar estos ajustes",
    loadFailed: "No se pudieron leer los ajustes de presencia de este dispositivo.",
    saveFailedTitle: "Ese cambio no se guardó",
    saveFailedApplied: "Se aplica hasta que Yappers se reinicie.",
    saveFailedUnchanged: "No se cambió nada.",
    saveFailedUnknown: "Puede que estos interruptores estén desactualizados. Vuelve a abrir esta página.",
  },
} as const;
