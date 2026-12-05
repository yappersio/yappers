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
    sent: "Invitación enviada",
    kind: (kind: "invite" | "join" | "code") =>
      kind === "invite" ? "Enlace de invitación personal" : kind === "join" ? "Enlace para unirse al Space" : "Enlace con código del Space",
    waiting: "Buscando esta invitación…",
    members: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? "1 miembro" : `${count} miembros`;
    },
    online: (count: number) => `${count} en línea`,
    invitedBy: (name: string, kind: "invite" | "join" | "code") =>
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

  // Press-to-play YouTube and provider embeds, and the sender's link preview card.
  embed: {
    playVideo: "Reproducir vídeo",
    loadPlayer: "Cargar reproductor de Spotify",
    providerTitle: (provider: string) => `Reproductor de ${provider}`,
    providerPlayer: (provider: string) => `Reproductor de ${provider}`,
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
    groupDescription: "Vistas previas de los enlaces que envías y recibes.",
    previews: "Usar vistas previas de enlaces",
    previewsDescription: "Los enlaces que envías llevan una vista previa creada a través de los servidores de Yappers: el sitio ve el servidor, nunca tu dirección. El servidor ve el enlace cuando lo envías. Quien lo lee no contacta con el sitio. También ves las vistas previas que envían otros.",
    previewsPrivate: "En modo privado no se crean vistas previas para tus enlaces. Las que envían otros las sigues viendo.",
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
