import { commandErrorMessage } from "../../commandErrors";
export const messagesMessages = {
  mobileNameUnavailable: "Nombre no disponible",
  // Direct-message navigation.
  navLabel: "Mensajes",
  directMessages: "Mensajes directos",
  searchPeople: "Buscar personas",
  goToPeople: "Ir a Personas",
  // Appearance inspector (design-system 10.9).
  appearanceTitle: "Apariencia",
  appearanceClose: "Cerrar apariencia",
  appearanceDefaultsTarget: "Valores predeterminados de Mensajes",
  appearanceChatTarget: "Este chat",
  appearanceGroupMessages: "Mensajes",
  appearanceGroupBackground: "Fondo",
  appearanceBackgroundFill: "Relleno",
  appearanceBackgroundNone: "Ninguno",
  appearanceBackgroundAccent: "Acento",
  appearanceManagedImage: "Tu imagen",
  appearanceIncomingBubble: "Sus mensajes",
  appearanceOutgoingBubble: "Tus mensajes",
  appearanceBubbleRadius: "Radio de las burbujas",
  appearanceNeutral: "Simple",
  appearanceSoft: "Burbuja suave",
  appearanceAccent: "Burbuja de acento",
  appearanceUndo: "Deshacer",
  appearanceOpen: "Apariencia del chat",
  appearanceImportBackground: "Elegir una imagen",
  appearanceChooseBackground: "JPEG, PNG o WebP. Se queda en este dispositivo.",
  appearanceImportingBackground: "Preparando imagen…",
  appearanceImportError: (
    error:
      | "unsupported-type"
      | "source-too-large"
      | "decode-failed"
      | "decode-timeout"
      | "dimensions-too-large"
      | "output-too-large"
      | "storage-failed",
  ) => {
    switch (error) {
      case "unsupported-type":
        return "Elige una imagen JPEG, PNG o WebP.";
      case "source-too-large":
        return "Esa imagen es demasiado grande.";
      case "decode-timeout":
        return "Esa imagen tardó demasiado en abrirse.";
      case "dimensions-too-large":
        return "Esa imagen tiene demasiados píxeles de ancho o alto.";
      case "output-too-large":
        return "Esa imagen sigue siendo demasiado grande tras optimizarla.";
      case "storage-failed":
        return "No se pudo guardar la imagen en este dispositivo.";
      case "decode-failed":
        return "No se pudo abrir esa imagen.";
    }
  },
  appearanceImageFit: "Ajuste de la imagen",
  appearanceImageCover: "Rellenar",
  appearanceImageContain: "Ajustar",
  appearanceImagePositionX: "Posición horizontal",
  appearanceImagePositionY: "Posición vertical",
  appearanceImageDim: "Oscurecimiento",
  appearanceImageBlur: "Desenfoque",
  appearanceImageTint: "Tinte",
  appearanceImageTintNone: "Ninguno",
  appearanceImageTintDark: "Oscuro",
  appearanceImageTintLight: "Claro",
  appearanceBackgroundUnavailable:
    "Falta esta imagen de fondo o no se puede leer.",
  appearanceRemoveBackground: "Quitar fondo",
  pixels: (value: string) => `${value} px`,

  // The classic view.
  choosePerson: "Elige a alguien con quien hablar",
  openConversationShort: "Abrir conversación",
  noAcceptedPeopleTitle: "Aún no tienes amigos",
  noAcceptedPeople:
    "Cuando seas amigo de alguien, escríbele aquí.",
  conversationWith: (name: string) => `Conversación con ${name}`,
  conversationActions: (name: string) => `Conversación con ${name}: más acciones`,
  openProfile: (name: string) => `Perfil de ${name}`,
  conversationStartDivider: "Inicio de la conversación en este dispositivo",
  conversationStartEmpty:
    "Saluda.",

  // Timeline.
  timelineLabel: (name: string) => `Mensajes con ${name}`,
  loadingHistory: "Cargando conversación…",
  loadingOlder: "Cargando mensajes anteriores…",
  retryOlder: "Reintentar",
  olderFailed: (code: string) =>
    commandErrorMessage("en", code, "messages.olderFailed"),
  historyFailedTitle: "No se pudo cargar este chat",
  historyFailed: (code: string) =>
    commandErrorMessage("en", code, "messages.historyFailed"),
  historyRefreshFailed: (code: string) =>
    commandErrorMessage("en", code, "messages.historyRefreshFailed"),
  retryHistory: "Reintentar",
  historySyncing: (percent: string) => `Sincronizando el historial desde tus otros dispositivos… ${percent}`,
  today: "Hoy",
  yesterday: "Ayer",
  newMessagesDivider: "Mensajes nuevos",
  needsNewerVersion: "Actualiza Yappers para ver este mensaje",
  unreadableMessage: "No se puede leer este mensaje",
  jumpToNew: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    if (count === 0) return "Ir a lo más reciente";
    return rules.select(count) === "one" ? "1 mensaje nuevo" : `${count} mensajes nuevos`;
  },
  newMessageAnnouncement: (name: string, text: string) => `${name}: ${text}`,
  authorYou: "Tú",
  messageActions: "Acciones del mensaje",
  copyText: "Copiar texto",
  copied: "Copiado",
  copyFailed: "No se pudo copiar al portapapeles.",
  // Edit and delete of the reader's own DMs (P-MULTI-DEVICE-DM, D4).
  editMessage: "Editar mensaje",
  deleteMessage: "Eliminar mensaje",
  editedMarker: "(editado)",
  saveEdit: "Guardar",
  cancelEdit: "Cancelar",
  editFailed: "No se pudo guardar la edición",
  deleteMessageTitle: "¿Eliminar este mensaje?",
  deleteMessageDetail:
    "Se elimina para todos. Una app modificada podría conservar una copia.",
  changeError: (code: string) => commandErrorMessage("en", code, "messages.changeError"),

  reactionFailed: "No se pudo cambiar la reacción",
  pinMessage: "Fijar mensaje",
  unpinMessage: "Dejar de fijar",
  pinnedMarker: "Fijado",
  pinnedOpen: "Mensajes fijados",
  pinnedClose: "Cerrar mensajes fijados",
  pinnedEmpty: "Aún no hay mensajes fijados en este chat.",
  pinnedLoading: "Cargando mensajes fijados…",
  pinnedErrorTitle: "No se pudieron cargar los mensajes fijados",
  pinnedMore: "Mostrar más",
  pinTimeline: (name: string) => `${name} fijó un mensaje`,
  pinFailed: "No se pudo fijar el mensaje",
  unpinFailed: "No se pudo dejar de fijar el mensaje",
  reactionError: (code: string) => commandErrorMessage("en", code, "messages.reactionError"),

  // Composer.
  pokes: {
    action: "Dar un toque",
    menu: (name: string) => `Acciones de toque para ${name}`,
    mute: "No aceptar toques de esta persona",
    unmute: "Aceptar toques de esta persona",
    received: (name: string) => `👋 ${name} te dio un toque`,
    peerOff: (name: string) => `${name} no acepta toques`,
    unreachable: "No se pudo contactar con su dispositivo para enviar el toque.",
    offline: "No está en línea",
    muted: (name: string) => `No aceptas toques de ${name}`,
    wait: (seconds: number) => `Espera ${seconds} s`,
    unavailable: "Dar toques no está disponible aquí",
    selfOff: "Activa «Recibir toques» para dar toques a amigos que también lo tengan activado.",
  },

  composerPlaceholder: (name: string) => `Escribe a ${name}`,
  mobileComposerPlaceholder: "Escribe…",
  composerLabel: (name: string) => `Mensaje para ${name}`,
  byteCount: (count: string, limit: string) => `${count} / ${limit}`,
  draftTooLarge: "Este mensaje es demasiado largo. Acórtalo para enviarlo.",
  send: "Enviar",
  sending: "Enviando…",
  sent: "Enviado",
  retrySend: "Enviar de nuevo",
  resendNeedsFiles: "Enviar de nuevo (vuelve a elegir los archivos para reenviarlos)",
  discardMessage: "Descartar",
  sendFailed: (code: string) => commandErrorMessage("en", code, "messages.sendFailed"),

  // Mailbox custody and authenticated device receipts.
  deliveryTickLabel: (
    label:
      | "waiting"
      | "sending"
      | "notSent"
      | "sent"
      | "delivered"
      | "read"
      | "notDelivered"
      | "unknown",
  ) => {
    switch (label) {
      case "waiting":
        return "Esperando para enviar";
      case "sending":
        return "Enviando";
      case "notSent":
        return "No enviado";
      case "sent":
        return "Enviado";
      case "delivered":
        return "Entregado";
      case "read":
        return "Leído";
      case "notDelivered":
        return "No entregado";
      case "unknown":
        return "Entrega desconocida";
    }
  },
  deliveryTickDescription: (
    label:
      | "waiting"
      | "sending"
      | "notSent"
      | "sent"
      | "delivered"
      | "read"
      | "notDelivered"
      | "unknown",
  ) => {
    switch (label) {
      case "waiting":
        return "Sale después de los mensajes anteriores.";
      case "sending":
        return "Enviando tu mensaje.";
      case "notSent":
        return "No se guardó. Inténtalo de nuevo o descártalo.";
      case "sent":
        return "Enviado desde tu cuenta; este dispositivo no tiene recibo.";
      case "delivered":
        return "Un dispositivo suyo confirmó que llegó.";
      case "read":
        return "La otra persona leyó este mensaje.";
      case "notDelivered":
        return "La entrega se detuvo. El mensaje se queda en este dispositivo.";
      case "unknown":
        return "No se pudo actualizar del todo el estado de la entrega.";
    }
  },
  // #33: the read of the conversation's message history failed, not delivery.
  deliveryRefreshFailed: (time: string) => `No se pudieron cargar los detalles del mensaje · intentado ${time}`,
  deliveryRefreshRetrying: "Cargando detalles del mensaje…",
  retryDeliveryFacts: "Reintentar",
  retryDelivery: "Reintentar entrega",
  retryRequested: "Reintento solicitado.",
  retryFailedTitle: "El reintento no empezó",
  cancelDelivery: "Cancelar entrega",
  cancelDeliveryTitle: "¿Cancelar esta entrega?",
  cancelDeliveryDetail: (name: string) =>
    `Deja de intentar llegar a ${name}. El mensaje se queda aquí.`,
  keepDelivery: "Seguir intentando",
  cancelRequested: "Envío cancelado.",
  cancelNothingTitle: "Nada que cancelar",
  cancelNothingDetail: "Esta entrega ya había terminado.",
  cancelNoLongerNeeded: "Esta entrega ya terminó; no hay nada que cancelar.",
  cancelFailedTitle: "La cancelación no funcionó",
  diagnosticCode: (code: string) => `Código de diagnóstico: ${code}`,

  // Conversation profile (design-system 10.9).
  profileEyebrow: "Perfil",
  profileAdvanced: "Avanzado",
  profileUnavailable: "Perfil no disponible",
  profileUnavailableDetail:
    "La amistad terminó, así que su perfil está oculto.",
  profileAbout: "Acerca de",
  profileGroupTrust: "Confianza",
  profileGroupHistory: "Historial",
  profileGroupFriendship: "Amistad",
  localControls: "En este dispositivo",
  localControlsDetail:
    "Cada uno de tus dispositivos guarda su propio historial.",
  clearThisDeviceEllipsis: "Borrar en este dispositivo…",
  clearThisDeviceTitle: "¿Borrar la copia de este dispositivo?",
  clearThisDeviceDetail: (name: string) =>
    `Tu chat con ${name} se quita de este dispositivo. No se puede deshacer.`,
  clearThisDeviceBoundary:
    "Su copia y tus otros dispositivos conservan la conversación.",
  clearConfirmWord: "borrar",
  clearConfirmPrompt: (word: string) => `Escribe "${word}" para confirmar`,
  confirmClearThisDevice: "Borrar del dispositivo",
  blockEllipsis: "Bloquear…",
  blockPerson: "Bloquear",
  blockTitle: (name: string) => `¿Bloquear a ${name}?`,
  blockDetail:
    "No puede enviarte mensajes ni ver los cambios de tu perfil. Puedes desbloquearlo cuando quieras en Personas.",
  // #37: a message's info (when it was sent and when this device received it), and this device's clock.
  messageInfo: "Información del mensaje",
  messageSentAt: "Enviado",
  messageReceivedAt: "Recibido",
  messageSource: "Origen",
  messageInfoClockNote: "Enviado es la hora del autor; Recibido es la de este dispositivo.",
  clockOff: (amount: string, behind: boolean) => (behind ? `El reloj de este dispositivo va ~${amount} atrasado` : `El reloj de este dispositivo va ~${amount} adelantado`),
  clockOffDetail: "Mientras tanto, los mensajes usan la hora del servidor, así que su orden sigue siendo correcto.",
  clockOffUncorrected: (amount: string) => `Los mensajes llevan la hora de este dispositivo, con ~${amount} de diferencia. Ajusta la hora correcta.`,
  clockAmount: (unit: "second" | "minute" | "hour", value: number) =>
    unit === "second" ? `${value} s` : unit === "minute" ? `${value} min` : `${value} h`,
  clockHowToFix: "Cómo arreglarlo",
  clockOpenSettings: "Abrir ajustes de fecha y hora",
  clockFixTitle: "Arreglar el reloj de este dispositivo",
  clockFixLead: "Activa la fecha y la hora automáticas:",
  clockFixSteps: {
    windows: "Configuración > Hora e idioma > Fecha y hora: activa Establecer la hora automáticamente y pulsa Sincronizar ahora.",
    macos: "Ajustes del Sistema > General > Fecha y hora: activa Establecer la fecha y la hora automáticamente.",
    linux: "En una terminal, ejecuta timedatectl set-ntp true.",
    android: "Ajustes > Sistema > Fecha y hora: activa Establecer la hora automáticamente.",
    ios: "Ajustes > General > Fecha y hora: activa Establecer automáticamente.",
  },
  // #182: request a friend's copy of this chat after a restore.
  historyShare: {
    drawerRow: "Solicitar historial",
    tipLabel: "Acerca de solicitar historial",
    tip: (name: string) =>
      `¿Te faltan chats en este dispositivo? Pídele a ${name} su copia. Lo aprueba una vez y los mensajes que elijas aparecen aquí. Las fotos y los archivos se cargan cuando los abres.`,
    rangeLegend: "Hasta dónde atrás",
    range7: "Últimos 7 días",
    range30: "Últimos 30 días",
    range90: "Últimos 90 días",
    rangeAll: "Todo",
    rangeDays: (days: number) => days === 1 ? "Último día" : `Últimos ${days} días`,
    chooseLine: (name: string) => `${name} lo aprueba una vez en su lado.`,
    ask: (name: string) => `Preguntar a ${name}`,
    waiting: (name: string) => `Esperando a ${name}`,
    getting: (done: number, total: number | null) =>
      total === null ? `${done} mensajes hasta ahora` : `${done} de unos ${total} mensajes`,
    done: "Historial añadido",
    doneButton: "Listo",
    ended: "Algunos mensajes no llegaron",
    noAnswer: "Aún sin respuesta",
    askAgain: "Preguntar de nuevo",
    stop: "Detener",
    stateAsked: "Solicitado",
    stateGetting: "Recibiendo mensajes",
    stateAdded: "Añadido",
    restoreHint: "Los mensajes antiguos no están en este dispositivo",
    restoreAction: "Solicitar historial",
    dismiss: "Descartar",
    messageInfo: (name: string) => `De la copia de ${name}`,
    restoredMarker: (name: string) => `(restaurado de la copia de ${name})`,
    restoredTip: (name: string) => `Este mensaje volvió desde la copia de ${name} tras una restauración. Es posible que falten las ediciones que hiciste después.`,
    bellRow: (name: string, range: string) => `${name} pide tu historial de chat · ${range}`,
    deviceLine: (time: string) => `Solicitado desde un dispositivo añadido hace ${time}`,
    cardSend: "Enviar",
    cardDecline: "Rechazar",
    confirmTitle: "¿Enviar tu historial de chat?",
    confirmText: (name: string, range: string) =>
      `${name} recibe tu copia de este chat (${range}). Di que sí solo si estás seguro de que es realmente esa persona.`,
    confirmSend: "Enviar",
    sending: "Enviando historial",
    sent: "Historial enviado",
    securityBell: (name: string, device: string) =>
      `Se solicitó el historial de chat con ${name} en ${device}`,
  },
  controlFailed: (code: string) =>
    commandErrorMessage("en", code, "messages.controlFailed"),
} as const;
