import { commandErrorMessage } from "../../commandErrors";
import type { ContactSnapshot } from "../../../bridge/backend";



export const peopleMessages = {
  restoreWaiting: "Esperando a que se verifique el contacto restaurado.",
  unnamedFriend: (tag: string) => `Amigo ${tag}`,
  unnamedPerson: (tag: string) => `Persona ${tag}`,
  botBadge: "BOT",
  botBadgeLabel: "Bot",
  botBadgeHelp: "Una cuenta automatizada. Lee y envía mensajes aquí como un miembro.",
  aiBadge: "IA",
  aiBadgeLabel: "Operado por una IA",
  aiBadgeHelp: "Un modelo de IA opera este bot. Lo que el bot puede leer aquí puede enviarse a la empresa que ejecuta el modelo. Un propietario o Admin del Espacio lo permitió y puede detenerlo.",
  title: "Personas",
  addFriend: "Añadir persona",
  friendInvite: "Invitación de amistad",
  prepareFriendInvite: "Reintentar la invitación de amistad",
  friendInviteUnavailable: "No se pudo preparar la invitación de amistad.",
  friendInvitePreparing: "Preparando la invitación de amistad…",
  showFriendInviteQr: "Mostrar código QR",
  search: "Buscar personas",
  searchResults: "Resultados de búsqueda de personas",
  searchResultCount: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? "1 resultado" : `${count} resultados`;
  },
  actions: "Acciones",
  addUsingFriendInvite: "Añadir con esta invitación",
  pending: "Pendientes",
  accepted: "Amigos",
  incomingRequestCount: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one"
      ? `${count} solicitud entrante`
      : `${count} solicitudes entrantes`;
  },
  ignored: "Ignorados",
  blocked: "Bloqueados",
  accept: "Aceptar",
  ignore: "Ignorar",
  block: "Bloquear",
  blockEllipsis: "Bloquear…",
  message: "Mensaje",
  messagePerson: (name: string) => `Escribir a ${name}`,
  acceptPerson: (name: string) => `Aceptar a ${name}`,
  blockPerson: (name: string) => `Bloquear a ${name}`,
  moreActions: (name: string) => `Más acciones para ${name}`,
  blockContactTitle: "Bloquear persona",
  blockContactDetail: (name: string) =>
    `¿Bloquear a ${name}? Se rechazarán sus solicitudes y mensajes. En un Space compartido, aún podría ver tus mensajes y oírte a través de otros miembros.`,
  blockContactBoundary:
    "Tu historial de mensajes aquí se conserva.",
  unblock: "Desbloquear",
  blockMemberTitle: (name: string) => `¿Bloquear a ${name}?`,
  blockMemberDetail:
    "Sus mensajes se ocultan, no los oirás y cualquier amistad termina. No se le avisa. En un Space compartido, aún podría ver tus mensajes y oírte a través de otros miembros.",
  blockMemberAlready: "Esta persona ya está bloqueada.",
  unblockPerson: (name: string) => `Desbloquear a ${name}`,
  unblockTitle: (name: string) => `¿Desbloquear a ${name}?`,
  unblockDetail: "La amistad no se recupera; puedes enviar una solicitud nueva.",
  unblockNotBlocked: "Esta persona ya no está bloqueada.",
  removeIgnored: "Quitar",
  removeIgnoredPerson: (name: string) => `Quitar la solicitud de ${name}`,
  removeIgnoredTitle: "¿Quitar esta solicitud?",
  removeIgnoredDetail: (name: string) => `${name} puede enviar otra solicitud más tarde.`,
  removeIgnoredGone: "Esta solicitud ya no está ignorada.",
  removeFriend: "Quitar amigo",
  removeFriendTitle: (name: string) => `¿Quitar a ${name}?`,
  removeFriendDetail:
    "La amistad termina. Cualquiera de los dos puede enviar una solicitud nueva.",
  removeFriendNotFriend: "Esta persona ya no está en tu lista de amigos.",
  relationshipError: (code: string) =>
    commandErrorMessage("en", code, "people.relationshipError"),
  /** The collections' designed empty states (THEME2): a short title, one true line. */
  emptyAcceptedTitle: "Aún no tienes amigos",
  emptyAcceptedDetail: "Comparte tu código de amigo o añade a alguien con el suyo.",
  /** Between your own code and the field for a friend's, on the empty friends list. */
  emptyAcceptedOr: "O",
  emptyPendingTitle: "No hay solicitudes",
  emptyPendingDetail: "Las solicitudes de amistad que envíes o recibas esperan aquí.",
  emptyIgnoredTitle: "Nadie ignorado",
  emptyIgnoredDetail: "Las solicitudes que ignoras esperan aquí, apartadas.",
  emptyBlockedTitle: "Nadie bloqueado",
  emptyBlockedDetail: "Las personas que bloqueas no pueden enviarte mensajes ni solicitudes.",
  noSearchResults: "No hay personas que coincidan en este grupo.",
  profileRequiredForRequest:
    "Configura un perfil de cuenta antes de enviar una solicitud de amistad.",
  requestNotice: {
    queued: {
      title: "Solicitud aún no enviada",
      detail: "Sale cuando estés en línea. Mantén Yappers abierto.",
    },
    retry_later: {
      title: "Ahora no pueden recibir solicitudes",
      detail: "Yappers enviará la tuya más tarde.",
    },
  },
  sendRequest: "Enviar solicitud",
  requestSent: "Solicitud enviada",
  askForFriendCode: "Pídele su código de amigo",
  sendingRequest: "Enviando…",
  preparingRequest: "Preparando solicitud…",
  requestSources: {
    groupTitle: "Solicitudes de amistad",
    withCode: "Personas que tienen mi código",
    withCodeDescription: "Cualquiera a quien diste tu código, enlace o QR.",
    fromSpaces: "Miembros de Spaces que compartimos",
    fromSpacesDescription: "Cualquiera en uno de tus Spaces.",
    loadFailed: "No se pudo leer este ajuste.",
    saveFailed: "Ese cambio no se guardó.",
  },
  aboutLabel: "Acerca de",
  zoomPhoto: "Ampliar la foto de perfil",
  identity: {
    fieldLabel: "Cuenta",
    copyCode: (code: string) => `Código de cuenta ${code}, copiar el código completo`,
    fullCode: "Código completo",
    copied: "Código de cuenta completo copiado",
    copyFailed: "No se pudo copiar el código de cuenta",
    hintsLabel: "Lo que sabes",
    friend: "En tu lista de amigos",
    blocked: "Bloqueaste a esta persona",
    ownLink: "Tu enlace de invitación",
    memberLink: "Enlace de invitación de",
    unnamedLink: "El enlace de invitación de un miembro",
    sharedSpaces: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? "Space compartido" : "Spaces compartidos";
    },
    bannedBefore: "Se le baneó aquí antes",
    removedBefore: "Se le expulsó de aquí antes",
    noteLabel: "Su nota",
    notFriendLabel: (name: string) => `Cuenta distinta — mismo nombre que tu amigo ${name}`,
    sameNameMember: "Mismo nombre que un miembro de aquí",
  },
  contextEmpty: "Elige a una persona para ver su perfil aquí.",
  contactState: (state: ContactSnapshot["state"]): string => {
    switch (state) {
      case "restoring":
        return "Esperando verificación";
      case "pending":
        return "Pendiente";
      case "accepted":
        return "Amigo";
      case "ignored":
        return "Ignorado";
      case "blocked":
        return "Bloqueado";
    }
  },
  error: (code: string): string => commandErrorMessage("en", code, "people.error"),
} as const;
