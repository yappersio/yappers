/**
 * Writing a message (test round 1, wave 4, the composer lane): the "Replying to" strip and the Reply
 * actions (T20), the @mention list (T22), pasted and dropped files and a long text sent as a file
 * (X4), and the emoji picker (B4). The Space and direct-message composers share all of it. The
 * refusals of a paste or a drop (`space_attachment_paste_too_large` and the others) are the file
 * errors' own, in `scopedSpaces.errorMessage`.
 */
const EMOJI_CATEGORY_LABELS: Readonly<Record<string, string>> = {
  "smileys-emotion": "Caritas y emociones", "people-body": "Personas y cuerpo",
  component: "Componentes", "animals-nature": "Animales y naturaleza", "food-drink": "Comida y bebida",
  "travel-places": "Viajes y lugares", activities: "Actividades", objects: "Objetos",
  symbols: "Símbolos", flags: "Banderas",
};

export const composerMessages = {
  // A reply (T20).
  reply: "Responder",
  replyingTo: (name: string) => `Respondiendo a ${name}`,
  replyingToSelf: "Respondiéndote a ti",
  replyAttachment: "Adjunto",
  cancelReply: "Cancelar respuesta",
  replyKeyEscape: "Esc",
  replyHintCancel: "para cancelar",
  /** Read out when a reply begins. */
  replyStarted: (name: string) => `Respondiendo a ${name}. Escribe tu respuesta.`,
  replyStartedToSelf: "Respondiéndote a ti. Escribe tu respuesta.",
  /** A reply asked for while an edit with unsaved changes is open. */
  replyDropsEditTitle: "¿Descartar tus cambios?",
  replyDropsEditDescription:
    "Responder cierra la edición y descarta tus cambios.",
  replyDropsEditConfirm: "Descartar y responder",

  // Discarding a message that failed to send (the last UI step).
  discardSendTitle: "¿Descartar este mensaje?",
  discardSendDetail:
    "No se envió y no tiene otra copia. Esto no se puede deshacer.",
  discardSendConfirm: "Descartar mensaje",
  discardSendFailed: "No se pudo descartar. Intenta descartar este mensaje de nuevo.",
  discardSendPending: "Descartando mensaje…",
  discardSendRetry: "Reintentar descarte",
  discardSendChanged: "Ese mensaje cambió mientras decidías.",

  // Mentions (T22).
  mentionListLabel: "Personas a las que puedes mencionar",
  channelListLabel: "Canales a los que puedes mencionar",
  mentionOnline: "En línea",
  emojiSuggestionLabel: "Sugerencias de emoji",

  // Kept sends this version cannot read, offered for discard when they fill the device's waiting
  // messages (`composer/unreadableSends.ts`).
  unreadableSends: {
    title: (count: number) =>
      count === 1 ? "1 mensaje guardado no se puede leer en esta versión" : `${count} mensajes guardados no se pueden leer en esta versión`,
    description: "Ocupan el espacio donde se guardan los mensajes nuevos hasta enviarse. Descártalos para enviar el tuyo.",
    discard: "Descartarlos",
    discarded: "Espacio liberado. Vuelve a enviar tu mensaje.",
    discardFailed: "No se pudieron descartar. Inténtalo de nuevo.",
  },

  // Files that are pasted or dropped (X4, B4).
  attachmentWaiting: "Reintenta o descarta primero el mensaje fallido anterior. Tus archivos y texto siguen aquí.",
  preparingFile: "Preparando archivo",
  filesBusy: "Otra acción con archivos sigue en curso. Inténtalo de nuevo en un momento.",
  // A file whose author, location or dates could not be removed before sending.
  unstrippedAttachments: {
    title: "No se pueden quitar los detalles de este archivo. ¿Enviarlo tal como está?",
    description: (names: string) => `${names} aún podría mostrar quién lo creó, de dónde vino y cuándo.`,
    confirmLabel: "Enviar tal como está",
  },
  // The hidden "/send-diags" (test 0.0.1 #68): the diagnostics and the log as one file in the tray.
  sendDiagnostics: {
    title: "¿Añadir tu diagnóstico a este chat?",
    description: "El informe de la app y el registro reciente se unen al mensaje en un solo archivo. Las claves y el texto de los mensajes nunca están ahí.",
    confirmLabel: "Añadir archivo",
  },
  // The hidden "/perf-diags" (test 0.0.1, m6): a timed tour of every look, its report in the tray.
  perfDiagnostics: {
    title: "¿Medir la fluidez de la app?",
    description: "Durante unos dos minutos la app recorre sola cada aspecto y sus páginas principales, y luego añade un informe a este chat. No contiene nombres ni mensajes.",
    confirmLabel: "Empezar",
    progressTitle: "Midiendo",
    cancel: "Detener",
    cancelled: "Medición detenida",
    saved: "Informe guardado",
    failed: "No se pudo terminar la medición",
  },
  filesNotWhileEditing: "No se pueden añadir archivos mientras editas un mensaje.",
  dropTitle: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one"
      ? "Suelta el archivo para añadirlo a tu mensaje"
      : `Suelta ${count} archivos para añadirlos a tu mensaje`;
  },
  dropHint: (max: number) => `Un mensaje puede llevar hasta ${max} archivos`,

  // A long text pasted into the composer.
  longTextTitle: "¿Enviar esto como archivo?",
  longTextDescription: (characters: string) =>
    `Tu mensaje tendría ${characters} caracteres.`,
  longTextDescriptionOverLimit: (characters: string, limit: string) =>
    `Son ${characters} caracteres, por encima del límite de ${limit}. Envíalo como archivo.`,
  /** A message limit as a phrase, for the prompt that says a text is over it. */
  limitCharacters: (count: string) => `${count} caracteres`,
  longTextPreviewLabel: "Inicio del texto",
  sendAsFile: "Enviar como mensaje.txt",
  keepAsText: "Mantener como texto",
  dontPaste: "No pegar",

  // The emoji picker (B4).
  emojiButton: "Emoji",
  emojiPickerLabel: "Selector de emoji",
  emojiSearchLabel: "Buscar emoji",
  emojiSearchPlaceholder: "Buscar emoji",
  emojiClearSearch: "Limpiar la búsqueda",
  emojiRecent: "Usados recientemente",
  emojiAll: "Todos los emoji",
  emojiResults: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? "1 emoji" : `${count} emoji`;
  },
  emojiNone: "Ningún emoji coincide.",
  emojiLoading: "Cargando emoji\u2026",
  emojiLoadFailed: "No se pudieron cargar los emoji.",
  emojiRetry: "Reintentar emoji",
  emojiCategories: "Categorías de emoji",
  emojiCategoryLabel: (key: string) => EMOJI_CATEGORY_LABELS[key] ?? key,
  emojiTone: "Tono de piel",
  emojiToneLabels: ["Tono predeterminado", "Tono claro", "Tono medio claro", "Tono medio",
    "Tono medio oscuro", "Tono oscuro"] as const,
  emojiVariantsTitle: (name: string) => `Variantes de ${name}`,
  emojiBack: "Volver a los emoji",
  pickEmoji: (name: string) => `Añadir ${name}`,
} as const;
