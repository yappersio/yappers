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
  activity: {
    playing: (name: string) => `Jugando a ${name}`,
    listening: (name: string) => `Escuchando ${name}`,
    using: (name: string) => `En ${name}`,
  },
  activitySettings: {
    title: "Estado de actividad",
    description: "Solo este dispositivo. Desactivado por defecto.",
    master: "Compartir lo que estoy haciendo",
    masterDescription:
      "Compara los juegos y aplicaciones en ejecución con una pequeña lista integrada cada pocos segundos.",
    privacy:
      "Solo el nombre de la aplicación coincidente, su tipo y cuándo empezó salen de este dispositivo. Tu lista de procesos nunca sale.",
    shareWith: "Compartir con",
    everyone: "Todos con quienes comparto presencia",
    friends: "Solo amigos",
    friendsDescription:
      "Solo los Space cuyos demás miembros actuales son todos tus amigos aceptados.",
    spaces: "Space elegidos",
    chooseSpaces: "Elegir Space",
    music: "Mostrar música",
    musicDescription:
      "Lee la sesión multimedia del sistema. macOS no tiene una API pública de Reproduciendo ahora, así que allí no se detecta música.",
    hidden: "Aplicaciones ocultas",
    hiddenDescription: "Una aplicación oculta nunca se comparte, ni siquiera mientras se ejecuta.",
    noHidden: "No hay nada oculto.",
    custom: "Tus aplicaciones",
    customDescription:
      "Añade una aplicación que el catálogo no conozca por su ejecutable o nombre de aplicación.",
    customExecutable: "Ejecutable o nombre de aplicación",
    customName: "Nombre visible",
    customKind: "Tipo",
    customPlaying: "Juego",
    customUsing: "Aplicación",
    addApp: "Añadir aplicación",
    removeApp: (name: string) => `Quitar ${name}`,
    preview: "Vista previa en directo",
    previewDescription: "Lo que otras personas ven ahora.",
    previewNothing: "Nada ahora mismo.",
    previewOff: "Compartir actividad está desactivado.",
    checkNow: "Comprobar ahora",
    lastChecked: (time: string) => `Comprobado ${time}`,
    mobileUnavailable:
      "La detección se ejecuta en el escritorio. Los teléfonos pueden mostrar lo que otros comparten y fijar un estado manual en el perfil.",
    invalidExecutable: "Introduce el ejecutable o nombre de aplicación.",
    invalidName: "Introduce un nombre visible.",
    invalidTooLong: "Esa entrada es demasiado larga.",
    tooManyApps: "Quita una aplicación antes de añadir otra.",
    loadFailedTitle: "No se pudieron cargar estos ajustes",
    loadFailed: "No se pudieron leer los ajustes de actividad de este dispositivo.",
    saveFailedTitle: "Ese cambio no se guardó",
    saveFailed: "Puede que compartir actividad esté desactivado o sin cambios.",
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
