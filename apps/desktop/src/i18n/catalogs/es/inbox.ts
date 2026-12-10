export const inboxMessages = {
  buddyNotificationBody: "¿Añadirlo también?",
  unread: "Sin leer",
  approved: "Aprobado",
  confirmRequest: (actor: string, space: string) => (space ? `${actor} / ${space}` : actor),
  title: "Notificaciones",
  empty: "No hay notificaciones nuevas",
  markAll: "Marcar todo como leído",
  markUnread: "Marcar como no leído",
  remove: "Quitar notificación",
  read: "Marcar como leído",
  today: "Hoy",
  earlier: "Antes",
  older: "Más antiguas",
  allNotifications: "Todas las notificaciones",
  accept: "Aceptar",
  decline: "Rechazar",
  approve: "Aprobar",
  call: "Devolver llamada",
  videoCall: "Devolver videollamada",
  recheck: "Volver a comprobar",
  open: "Abrir",
  now: "Ahora",
  always: "Siempre activado",
  categories: "Categorías de notificaciones",
  reactions: "Reacciones a mis mensajes",
  voice: "Actividad de voz de tus amigos",
  inviteBackground: "Mantén Mensajes activo para recibir invitaciones con la app cerrada.",
  failed: "No se pudo terminar. Inténtalo de nuevo.",
  storage: "No se pudieron guardar las notificaciones en este dispositivo",
  delivery: "Registro de entregas",
  diagnostics: "Diagnóstico",
  category: (
    key: "friends" | "spaces" | "messages" | "calls" | "security" | "backup" | "files" | "app",
  ) =>
    (
      ({
        friends: "Amigos",
        spaces: "Spaces",
        messages: "Mensajes",
        calls: "Llamadas",
        security: "Seguridad",
        backup: "Copias de seguridad",
        files: "Archivos",
        app: "App",
      }) as Record<string, string>
    )[key],
  outcome: (
    key:
      | "accepted"
      | "declined"
      | "handled"
      | "read"
      | "returned"
      | "joined"
      | "added"
      | "verified"
      | "gone"
      | "dismissed",
  ) =>
    (
      ({
        accepted: "Aceptada",
        declined: "Rechazada",
        handled: "Atendida en otro sitio",
        read: "Leída",
        returned: "Llamada devuelta",
        joined: "Space abierto",
        added: "Añadido",
        verified: "Verificado",
        gone: "Ya no está esperando",
        dismissed: "Ahora no",
      }) as Record<string, string>
    )[key],
};
export const inboxTitles = {
  reportReceived: "Informe recibido",
  friendRequest: (a: string) => `${a} quiere ser tu amigo`,
  friendAccepted: (a: string) => `${a} ya está en tu lista de amigos`,
  messageRequest: (a: string) => `${a} envió una solicitud de mensaje`,
  joinRequest: (a: string) => `${a} quiere unirse`,
  joinApproved: "Se aprobó tu solicitud para unirte",
  joinDeclined: "Se rechazó tu solicitud para unirte",
  spaceInvite: (a: string) => `${a} te invitó`,
  roleChanged: "Tu rol en el Space cambió",
  ownershipOffered: (a: string) => (a ? `${a} te ofreció la propiedad` : "Te ofrecieron la propiedad"),
  spaceRemoved: "Tu acceso al Space terminó",
  mention: (a: string, n: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(n) === "one" ? `${a} te mencionó` : `${n} menciones nuevas`;
  },
  reply: (a: string, n: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(n) === "one" ? `${a} te respondió` : `${n} respuestas nuevas`;
  },
  roleMention: (a: string, n: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(n) === "one"
      ? `${a} mencionó a tu grupo`
      : `${n} menciones nuevas a tu grupo`;
  },
  directMessage: (a: string, n: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(n) === "one"
      ? `${a} envió un mensaje`
      : `${a}: ${n} mensajes nuevos`;
  },
  channelMessage: (a: string) => `${a} publicó en el canal`,
  reaction: (a: string) => (a ? `${a} reaccionó a tu mensaje` : "Una reacción nueva a tu mensaje"),
  missedCall: (a: string) => `${a}: llamada perdida`,
  missedVideoCall: (a: string) => `${a}: videollamada perdida`,
  voiceActivity: (a: string) => `${a} está en voz`,
  screenShare: (a: string) => `${a} está compartiendo su pantalla`,
  historyRequest: (a: string) => `${a} pide tu historial de chat`,
  historyRequestedElsewhere: (a: string) => `Se pidió el historial de chat con ${a} en otro sitio`,
  deviceAdded: "Se añadió un dispositivo nuevo a tu cuenta",
  deviceRemoved: "Se quitó un dispositivo de tu cuenta",
  accountRestored: "Tu cuenta se restauró en un dispositivo nuevo",
  buddyPicked: (a: string) => `${a} te hizo amigo de confianza`,
  backupStale: "Vuelve a comprobar tu copia de seguridad",
  backupFound: "Se encontró la copia de seguridad de tu cuenta",
  downloadComplete: "Descarga terminada",
  downloadFailed: "Falló la descarga",
  updateAvailable: "Hay una actualización lista",
  deliveryDegraded: "La entrega a amigos sin conexión puede retrasarse",
  oldDataReminder: "Tus datos antiguos siguen en este dispositivo",
};
export const backupBuddyMessages = {
  title: "Amigo de confianza",
  action: (name: string) => `Añadir a ${name} como amigo de confianza`,
  actionShort: "Añadir como amigo de confianza",
  manage: "Ajustes del amigo de confianza",
  stop: "Quitar",
  benefit:
    "Cada uno guarda la copia de seguridad cifrada del otro; cualquiera de los dos puede restaurar desde el otro.",
  enable: "También se activarán las copias de seguridad entre amigos.",
  stopTitle: "Quitar amigo de confianza",
  stopDescription: "Este amigo dejará de ser un amigo de confianza.",
  done: "Amigo de confianza añadido",
  stopped: "Amigo de confianza quitado",
  alreadyKnown: "Ese cambio ya estaba aplicado.",
  stale: "Ya hay una declaración de confianza más reciente. Actualiza y vuelve a intentarlo.",
  states: {
    none: (name: string) => `${name} aún no es un amigo de confianza`,
    requested: (name: string) => `${name} te pidió ser amigos de confianza`,
    trusted: (name: string) => `Esperando a que ${name} también confíe en ti`,
    mutual: (name: string) => `${name} guardará tu copia de seguridad; aún sin comprobar`,
    verified: (name: string) => `${name} guarda tu copia de seguridad, verificado`,
  },
  addBack: "Añadirlo también",
  tagWaiting: "Esperando",
  tag: "De confianza",
  protectedBy: (names: string) => `Protegido por ${names}`,
  youProtect: (names: string) => `Proteges a ${names}`,
  nudge: "Haz copia de seguridad con un amigo",
  nudgeAction: "Configurar",
  notFriend: "Primero tienes que ser amigos",
  failed: "No se pudo actualizar tu amigo de confianza. Inténtalo de nuevo.",
};
