import { commandErrorMessage } from "../../commandErrors";
/**
 * How a message's text shows (test round 1, wave 4): the markup, links, mentions, Space invitation
 * cards, link embeds and the line a reply quotes, and the Settings > Privacy group that governs
 * links and previews.
 */
export const messageBodyMessages = {
  unknownChannelChip: "#canal-desconocido",
  unknownChannelLabel: "Un canal que no puedes ver",
  markup: {
    spoilerHidden: "Spoiler oculto. Pulsa para mostrarlo.",
    codeLabel: (language: string | null) => (language === null ? "Código" : `Código, ${language}`),
    copyCode: "Copiar código",
    codeCopied: "Copiado",
    codeCopyFailed: "No se pudo copiar el código.",
  },

  // The question a link asks before it opens.
  link: {
    confirmTitle: "¿Abrir este enlace?",
    confirmDescription: "Se abre en tu navegador. Abre solo enlaces en los que confíes.",
    confirmLabel: "Abrir enlace",
    openFailed: "No se pudo abrir el enlace.",
    asciiForm: (host: string) =>
      `El nombre usa letras que pueden parecerse a otras. Los navegadores lo ven como ${host}.`,
    credentials:
      "El sitio real es la parte en negrita después de la “@”.",
    trustLabel: (host: string) => `Confiar en ${host}`,
    trustDescription:
      "Los enlaces a este sitio se abren sin preguntar. Puedes deshacerlo en Ajustes > Privacidad.",
  },

  // A Space invitation link inside the text (the card under it says the rest).
  spaceLink: {
    label: "Enlace de invitación al Space",
  },

  // The card under a message that holds a Space invitation link.
  invite: {
    title: "Invitación al Space",
    kind: (kind: "invite" | "join") => (kind === "invite" ? "Enlace de invitación personal" : "Enlace para unirse al Space"),
    waiting: "Buscando esta invitación…",
    members: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? "1 miembro" : `${count} miembros`;
    },
    online: (count: number) => `${count} en línea`,
    invitedBy: (name: string, kind: "invite" | "join") =>
      kind === "invite" ? `Invitación de ${name}` : `Compartido por ${name}`,
    needsApproval: "Unirse requiere aprobación",
    expires: (when: string) => `Caduca ${when}`,
    join: "Unirse",
    open: "Abrir",
    retry: "Reintentar",
    loadPreview: "Cargar vista previa",
    loadHint: "Enlace privado. Carga su vista previa.",
    joinLabel: (name: string) => `Unirse a ${name}`,
    openLabel: (name: string) => `Abrir ${name}`,
    member: "Ya eres miembro",
    states: {
      expired: "Caducada",
      revoked: "Revocada",
      notForYou: "No es para ti",
      invalid: "No válida",
      unreachable: "Inaccesible",
      needsUpdate: "Necesita una actualización",
    },
    details: {
      expired: "Esta invitación ha caducado.",
      revoked: "Se retiró.",
      notForYou: "Se creó para otra persona.",
      invalid: "Este no es un enlace de invitación que funcione.",
      unreachable: "No se pudo contactar con nadie para comprobarlo.",
      needsUpdate: "El dispositivo que lo compartió necesita actualizar Yappers para esto.",
    },
  },

  // Embeds under a message: images, YouTube videos and video links.
  embed: {
    openImage: (name: string) => `Abrir imagen ${name}`,
    loadImage: "Cargar imagen",
    loadPreview: "Cargar vista previa",
    loadingImage: "Cargando imagen…",
    failures: {
      unavailable: "No se pudo cargar la imagen.",
      tooLarge: "La imagen es demasiado grande para previsualizarla.",
      failed: "No se pudo mostrar la imagen.",
    },
    retry: "Reintentar",
    playVideo: "Reproducir vídeo",
    playAudio: "Reproducir audio",
    loadPlayer: "Cargar reproductor de Spotify",
    providerTitle: (provider: string) => `Reproductor de ${provider}`,
    providerPlayer: (provider: string) => `Reproductor de ${provider}`,
    loadingMedia: "Cargando contenido…",
    mediaTooLarge: "Demasiado grande para reproducirlo aquí. Ábrelo en tu navegador.",
    mediaUnsupported: "Este contenido no se puede reproducir aquí. Ábrelo en tu navegador.",
    mediaUnavailable: "No se pudo cargar el contenido. Inténtalo de nuevo o ábrelo en tu navegador.",
    twitchUnsupported: "Twitch no se puede reproducir aquí. Ábrelo en tu navegador.",
    spotifyManualPlay: "Spotify requiere pulsar Reproducir dentro de su reproductor tras cargarlo.",
    stopVideo: "Detener",
    openInBrowser: "Abrir en el navegador",
    openLink: (title: string) => `Abrir ${title}`,
  },

  // The line above a reply.
  reply: {
    deleted: "El mensaje original se eliminó",
    missing: "El mensaje original no está disponible",
    attachment: "Adjunto",
    noText: "Mensaje",
    quoteLabel: (author: string, excerpt: string) =>
      `Respuesta a ${author}: ${excerpt}. Ir al mensaje.`,
    jumpFurther: "Ese mensaje está más atrás.",
    keepLoading: "Seguir cargando",
    jumpMissing: "Ese mensaje ya no está aquí.",
    jumpFailed: "No se pudo abrir ese mensaje.",
    retry: "Reintentar",
  },

  // Settings > Privacy: link previews and the sites whose links open without asking.
  settings: {
    groupTitle: "Vistas previas de enlaces",
    groupDescription: "Qué pueden cargar los enlaces antes de que los pulses.",
    previews: "Cargar vistas previas de enlaces",
    previewsDescription:
      "Muestra imágenes, títulos y detalles de invitaciones. Los sitios pueden ver tu IP.",
    previewsPrivate:
      "Las vistas previas están desactivadas en modo privado. Cambia a Estándar para cargarlas.",
    previewsUnavailable: "No se pudieron leer los ajustes de vistas previas.",
    previewsSaveFailed: (code: string): string => commandErrorMessage("en", code),
    trustedTitle: "Sitios de confianza",
    trustedDescription: "Los enlaces a estos sitios se abren sin preguntar.",
    trustedEmpty: "Aún no hay sitios de confianza. Elige «Confiar» cuando un enlace pida abrirse.",
    untrust: (host: string) => `Dejar de confiar en ${host}`,
    untrustConfirmTitle: (host: string) => `¿Dejar de confiar en ${host}?`,
    untrustConfirmDescription: "Los enlaces a este sitio preguntarán antes de abrirse en este dispositivo.",
    untrustConfirmAction: "Dejar de confiar",
  },
} as const;
