import { commandErrorMessage } from "../../commandErrors";
// Catalog for the scoped-protocol (ADR 0055) Space surface (plan slices
// S7b2b-d): the Space rail, channel sidebar, channel view, timeline,
// composer and their create dialogs, plus members/invites, join policy and
// requests, the Space avatar, categories/channel ordering, per-channel
// search and message attachments, (plan slice S36a) kick, ban, unban and
// leave, (plan slice S36b) roles and the Admin class, and (plan slice S36c)
// private, read-only and announcement channels and a channel's access
// list. It replaced the
// legacy room-protocol `spaces.ts` catalog at the S7b2e cutover.
//
// `errorMessage` covers every `ScopedErrorCode` (`bridge/scopedValidation.ts`)
// plus a closed set of purely local client-side validation codes no backend
// command ever returns (`scoped_avatar_*`, synthesized by
// `ScopedSpaceAvatarEditor.tsx` before it ever calls the bridge) -- not typed
// against that narrower union so both families share one switch instead of
// two error-rendering paths. S7b2d adds the legacy picker/selection codes
// `pickSpaceAttachments`/`discardSpaceAttachmentSelection`/
// `removeSpaceAttachmentSelectionFile` (reused as-is for the scoped
// composer, see `ScopedComposer.tsx`'s own doc) can return -- every code
// `state/attachment_selections.rs`'s own `map_attachment_selection_error` and
// `pick_space_attachments`'s/`discard_space_attachment_selection`'s/
// `remove_space_attachment_selection_file`'s own direct arms in
// `commands.rs` produce -- plus `space_authority_unavailable`,
// `state_unavailable`, `backend_unavailable` and `device_unlock_failed`,
// each independently reachable from those same calls or from the new
// `scoped_send_attachments`/`scoped_fetch_attachment`/
// `scoped_export_attachment` commands (see `scopedAttachmentsBridge.ts`'s
// own doc for why the latter three also surface the broader legacy codes,
// not only the closed `ScopedErrorCode` set). The device-unlock guard every
// scoped command runs can also return the `platform_vault_*` codes, which
// keep the shared actionable copy from `feedback.ts`.

import type { ScopedPermission } from "../../../bridge/scopedValidation";
import type { Remaining } from "../../../features/scopedSpaces/inviteShare";




export const scopedSpacesMessages = {
  relays: {
    title: "Servidores de retransmisión del Space",
    priority: "Tus propios ajustes de conexión tienen prioridad.",
    change: "Cambiar", view: "Ver",
    server: (position: number) => `Servidor ${position}`,
    connected: "Conectado",
    connecting: "Conectando",
    unreachable: "Inaccesible",
    latency: (milliseconds: number) => `${milliseconds} ms`,
    saved: "Servidores de retransmisión del Space actualizados.",
    none: "No hay retransmisiones configuradas para este Space.",
    invalid: "Introduce hasta tres direcciones HTTPS diferentes sin ruta.",
    clearTitle: "¿Borrar las retransmisiones del Space?",
    clearDescription: "Solo se borrarán las preferencias de servidor de este Space.",
    // R7-4: a device-local switch; privacy mode uses a Space's own relays only once it is on.
    trust: "Confiar en la retransmisión de este Space",
    trustHint: "Puede hacer este Space más rápido. También funciona sin ella.",
    trustChanged: "La retransmisión de este Space cambió. ¿Confiar de nuevo?",
    trustFailed: "Tu elección no se guardó. Inténtalo de nuevo.",
  },
  railTitle: "Spaces",
  railLoading: "Cargando Spaces…",
  railEmptyTitle: "Aún no hay Spaces",
  railEmptyDescription:
    "Crea un Space para empezar a chatear con las personas que invites.",
  railErrorTitle: "Spaces no disponibles",
  ownerBadge: "Propietario",

  dashboardTitle: "Tus Spaces",
  dashboardSort: "Ordenar Spaces",
  dashboardSortActivity: "Actividad más reciente",
  dashboardSortName: "Nombre",
  dashboardSortUnread: "Sin leer primero",
  dashboardSortDock: "Orden del Dock",
  dashboardNavSpaces: "Spaces por actividad más reciente",
  dashboardUnreadTitle: "Sin leer y menciones",
  dashboardVoiceTitle: "Voz en directo",
  dashboardRecentTitle: "Canales recientes",
  dashboardChannelsEmpty: "No hay canales de texto disponibles.",
  dashboardNoUnread: "Estás al día.",
  dashboardNoVoice: "No hay canales de voz en directo.",
  dashboardLoading: "Cargando actividad de Spaces\u2026",
  dashboardRefreshFailed: "No se pudo actualizar la actividad de Spaces.",
  directoryOverflowTitle: "Directorio de Spaces lleno",
  directoryOverflow: (count: number) =>
    `${count === 1 ? "1 Space no aparece" : `${count} Spaces no aparecen`} porque el directorio de Spaces de la cuenta está lleno. Sal de un Space para hacer sitio.`,
  dashboardUnknown: "Aún no disponible",
  dashboardOnlineUnknown: "Recuento en línea no disponible",
  dashboardNoActivity: "Actividad reciente no disponible",
  dashboardActivity: (when: string) => `Última actividad ${when}`,
  dashboardMembers: (count:number,formatted:string) => {
    const rules = new Intl.PluralRules("es-ES");
    return `${formatted} ${rules.select(count) === "one" ? "miembro" : "miembros"}`;
  },
  dashboardOnline: (count: string) => `${count} en línea`,
  dashboardMentions: (count:number,formatted:string) => {
    const rules = new Intl.PluralRules("es-ES");
    return `${formatted} ${rules.select(count) === "one" ? "mención" : "menciones"}`;
  },
  dashboardMentionsAtLeast: (count:number,formatted:string) => {
    const rules = new Intl.PluralRules("es-ES");
    return `Al menos ${formatted} ${rules.select(count) === "one" ? "mención" : "menciones"}`;
  },
  dashboardMentionsPartial: "Puede que falten algunas menciones.",
  dashboardChannelInSpace: (channel: string, space: string) => `${channel} en ${space}`,
  dashboardVoicePeople:(count:number,formatted:string)=> {
    const rules = new Intl.PluralRules("es-ES");
    return `${formatted} ${rules.select(count) === "one" ? "persona" : "personas"}`;
  },
  dashboardVoiceEmpty:"No hay nadie aquí",
  dashboardPeopleMore: (count: string) => `+${count} más`,
  dashboardChannelsMore: (count: string) => {
    const rules = new Intl.PluralRules("es-ES");
    return `+${count} ${rules.select(Number(count)) === "one" ? "canal" : "canales"} más`;
  },
  dashboardVoiceMore: (count: string) => {
    const rules = new Intl.PluralRules("es-ES");
    return `+${count} ${rules.select(Number(count)) === "one" ? "sala" : "salas"} de voz más`;
  },

  createSpace: "Crear Space",
  createSpaceDialogTitle: "Crear un Space",
  spaceNameLabel: "Nombre del Space",
  spaceNameRequired: "Escribe un nombre de Space.",

  sidebarLoading: "Cargando canales…",
  sidebarErrorTitle: "Canales no disponibles",
  sidebarEmpty: "Crea un canal de texto o de voz para empezar.",
  uncategorisedChannels: "Canales",
  selectChannelPrompt: "Selecciona un canal para ver sus mensajes.",

  createChannel: "Crear canal",
  createChannelDialogTitle: "Crear un canal",
  channelNameLabel: "Nombre del canal",
  channelNameRequired: "Escribe un nombre de canal.",

  create: "Crear",
  creating: "Creando…",
  cancel: "Cancelar",
  retry: "Reintentar",

  invalidLinkTitle: "Ese enlace no es válido.",
  invalidLinkDescription:
    "Este Space o canal no está en este dispositivo.",
  backToSpaces: "Volver a Spaces",

  timelineLoading: "Cargando mensajes…",
  timelineErrorTitle: "Mensajes no disponibles",
  catchingUpLine: "Recibiendo este canal de los miembros del Space.",
  timelineLabel: (channelName: string) => `Mensajes en ${channelName}`,
  loadOlder: "Cargar mensajes anteriores",
  loadingOlder: "Cargando mensajes anteriores…",
  loadingNewer: "Cargando mensajes más recientes…",

  editedMarker: "(editado)",
  arrivedAfterRemoval: "llegó tras la expulsión",
  // The Space double tick (plan slice M07e2, owner decision 57): never a
  // claim that the message was read.
  messageSent: "Enviado",
  messageDelivered: "Entregado",
  deletedMessage: "Mensaje eliminado",
  keyPendingMessage: "Esperando para desbloquear este mensaje…",
  // #168: the (?) on the first message of a run of locked messages.
  keyPendingTipLabel: "Acerca de los mensajes bloqueados",
  keyPendingTipNote:
    "Recibiendo la clave de este mensaje desde otros miembros. Puede tardar unos minutos; se abrirá solo.",
  contentPendingMessage: "El contenido del mensaje aún se está descargando…",
  malformedMessage: "No se pudo mostrar este mensaje.",
  emptyMessageContent: "(sin contenido)",

  // Received attachments (S7b2d, brief item 3).
  attachmentSave: "Guardar…",
  attachmentSaving: "Guardando…",
  attachmentSaved: (destination: string) => `Guardado en ${destination}`,
  attachmentDownload: "Descargar",
  attachmentPending: "Esperando…",
  attachmentUnavailable: "No disponible",
  attachmentWaitingHolder: "Esperando a que se conecte alguien que tenga este archivo",
  attachmentPaused: (received: string, total: string) => `En pausa, ${received} de ${total}`,
  attachmentRetrying: (received: string, total: string) => `Reintentando, ${received} de ${total}`,
  attachmentRetryingShort: "Reintentando",
  attachmentRetry: "Reintentar",
  attachmentWaitSenderOffline: "El remitente está sin conexión. Se descarga cuando vuelva",
  attachmentWaitNetworkOffline: "Estás sin conexión. Continúa cuando vuelvas a estar en línea",
  attachmentWaitNoHolder: "No se pudo contactar a nadie que tenga este archivo. Se reintenta solo",
  attachmentRetryStillWaiting: "Sigue sin haber de quién descargar. Sigue intentándolo solo",
  attachmentRetryNothing: "Nada que reintentar: esta descarga ya no está en espera",
  attachmentCancelWait: "Cancelar descarga",
  attachmentHeld: "En espera",
  attachmentNewcomerHeld: "Los archivos como este de miembros nuevos se retienen un tiempo",

  editMessage: "Editar mensaje",
  deleteMessage: "Eliminar mensaje",
  saveEdit: "Guardar",
  cancelEdit: "Cancelar edición",
  deleting: "Eliminando…",

  composerPlaceholder: (channelName: string) => `Escribe en #${channelName}`,
  send: "Enviar",
  sending: "Enviando…",

  // Composer attachments (S7b2d, brief item 2).
  attachFiles: "Adjuntar archivos",

  unreadCount: (display: string) => `${display} sin leer`,

  // Per-channel message search (S7b2d, brief item 1).
  searchOpen: "Buscar mensajes",
  searchClose: "Cerrar búsqueda",
  searchQueryPlaceholder: (channelName: string) => `Buscar en #${channelName}`,
  searching: "Buscando…",
  searchPrompt: "Busca en los mensajes de este canal.",
  searchResultsEmpty: (query: string) => `Ningún mensaje coincide con “${query}”.`,
  searchResultsErrorTitle: "Búsqueda no disponible",
  searchResultsLabel: (channelName: string) => `Resultados de búsqueda en ${channelName}`,
  searchMore: "Más resultados",
  searchPrevious: "Resultados más recientes",
  searchLoadingMore: "Cargando más resultados…",
  searchQueryRejectionMessage: (
    reason: "empty" | "too_long" | "control_characters",
  ): string => {
    switch (reason) {
      case "empty":
        return "Escribe una búsqueda.";
      case "too_long":
        return "Esa búsqueda es demasiado larga.";
      case "control_characters":
        return "Quita los caracteres especiales de la búsqueda.";
    }
  },

  // Members and invites (S7b2c, brief items 1-2).
  members: "Miembros",
  memberPanelTitle: "Miembros",
  memberPanelLoading: "Cargando miembros…",
  memberPanelErrorTitle: "Miembros no disponibles",
  memberPanelEmpty: "Aún no hay miembros.",
  closePanel: "Cerrar panel",

  // Kick, ban, unban and leave (S36a).
  memberActions: (name: string) => `Acciones de miembro para ${name}`,
  removeMember: "Quitar del Space",
  removeMemberTitle: (name: string) => `¿Quitar a ${name} de este Space?`,
  removeMemberDetail:
    "Pierde el acceso a los canales de este Space. Una invitación nueva le permite volver a unirse.",
  banMember: "Banear",
  banMemberTitle: (name: string) => `¿Banear a ${name}?`,
  banMemberDetail:
    "Pierde el acceso y no puede volver a unirse hasta que se le readmita.",
  leaveSpace: "Salir del Space",
  leaveSpaceTitle: "¿Salir de este Space?",
  leaveSpaceDetail: "Pierdes el acceso a sus canales. Solo una invitación nueva te permite volver a unirte.",
  leaveSpaceGone: "Ya no estás en este Space.",
  memberGone: (name: string) => `${name} ya no está en este Space.`,
  bannedHeading: "Baneados",
  unbanMember: "Readmitir",
  unbanMemberLabel: (name: string) => `Readmitir a ${name}`,
  // The banned page of Space settings > Moderation (0.0.1 test #93).
  bansSearchLabel: "Buscar una persona baneada",
  bansSearchPlaceholder: "Buscar por nombre",
  bansUnknownPerson: "Nombre no disponible",
  bansEmpty: "No hay nadie baneado.",
  bansNoMatch: "Ninguna persona baneada tiene ese nombre.",
  bansLoading: "Cargando personas baneadas",
  bansMeta: (date: string | null, by: string | null): string =>
    date !== null && by !== null ? `Baneado el ${date} por ${by}` : date !== null ? `Baneado el ${date}` : by !== null ? `Baneado por ${by}` : "Baneado",
  unbanTitle: (name: string) => `¿Readmitir a ${name}?`,
  unbanDetail: "Puede volver a unirse al Space con una invitación nueva.",
  unbanned: (name: string) => `Se readmitió a ${name}.`,
  spaceDepartedNotice: (name: string) => `Ya no eres miembro de ${name}.`,

  // P-MODERATION-SCALE: purges, prunes, slow mode and the new-member wait.
  deleteRecentMessages: "Eliminar mensajes recientes",
  deleteRecentMessagesTitle: (name: string) => `¿Eliminar los mensajes de ${name}?`,
  deleteRecentMessagesDetail:
    "Desaparecen para todos, con sus adjuntos y reacciones. No se puede deshacer.",
  deleteMessagesConfirm: "Eliminar mensajes",
  purgeWindowLabel: "Mensajes desde",
  banPurgeLabel: "Eliminar también sus mensajes",
  purgeWindows: {
    none: "No eliminar ninguno",
    hour: "Última hora",
    day: "Últimas 24 horas",
    week: "Últimos 7 días",
    all: "Siempre",
  },
  purgeCounting: "Contando…",
  purgeCount: (count: number, formatted: string) => {
    const rules = new Intl.PluralRules("es-ES");
    return `Al menos ${formatted} ${rules.select(count) === "one" ? "mensaje" : "mensajes"} en este dispositivo.`;
  },
  modifiedClientNote: "Una app modificada podría conservar copias.",
  pruneHeading: "Mensajes antiguos",
  pruneHint: "Elimina mensajes antiguos de todos los canales para liberar espacio.",
  pruneOpen: "Eliminar mensajes antiguos…",
  pruneTitle: "¿Eliminar mensajes antiguos?",
  pruneDetail:
    "Los mensajes más antiguos que esto desaparecen para todos, con sus adjuntos. No se puede deshacer.",
  pruneAgeLabel: "Más antiguos que",
  pruneAges: { month: "30 días", quarter: "90 días", half: "6 meses", year: "1 año" },
  pruneKeepPinned: "Mantener los mensajes fijados",
  pruneCount: (messages: string, attachments: string, oldest: string) =>
    `Al menos ${messages} mensajes y ${attachments} adjuntos en este dispositivo, el más antiguo del ${oldest}.`,
  pruneNothing: "No hay nada tan antiguo en este dispositivo.",
  pruneTypePrompt: (space: string) => `Escribe ${space} para confirmar`,
  slowModeLabel: "Modo lento",
  slowModeHint: "Cuánto esperan los miembros entre mensajes.",
  slowModeChoice: (seconds: number) =>
    seconds === 0
      ? "Desactivado"
      : seconds < 60
        ? `${seconds} s`
        : seconds < 3_600
          ? `${seconds / 60} min`
          : `${seconds / 3_600} h`,
  newMemberWaitLabel: "Espera de miembros nuevos",
  newMemberWaitHint:
    "Cuánto esperan los miembros nuevos para publicar. El primer día también limita enlaces, archivos y menciones.",
  newMemberWaitChoice: (minutes: number) => {
    if (minutes === 0) return "Desactivado";
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(minutes) === "one" ? "1 minuto" : `${minutes} minutos`;
  },
  settingSaveFailed: (reason: string) => reason.includes("Detail code:") || reason.includes("Ayrıntı kodu:") ? reason : `No se guardó. ${reason}`,
  waitTime: (minutes: number, seconds: number) =>
    minutes > 0 ? `${minutes} min ${String(seconds).padStart(2, "0")} s` : `${seconds} s`,
  composerTooFast: (wait: string) => `Estás enviando mensajes demasiado rápido. Espera ${wait}.`,
  composerSlowModeWait: (wait: string) => `Modo lento. Puedes enviar de nuevo en ${wait}.`,
  composerNewMemberWait: (wait: string) => `Los miembros nuevos esperan antes de publicar. Tiempo restante: ${wait}.`,
  composerSlowModeOn: (interval: string) => `Modo lento: ${interval}`,
  // #56: a newcomer's first day in a Space with a new-member wait, said before a send.
  newcomerLeft: (left: { unit: "hour" | "minute"; value: number }) => (left.unit === "hour" ? `${left.value} h` : `${left.value} min`),
  composerNewcomer: (left: string) => `Acabas de llegar: los enlaces, archivos y menciones adicionales se desbloquean en ${left}`,
  composerNewcomerLink: (left: string) => `Los enlaces se desbloquean en ${left}. Quita el enlace para enviar.`,
  composerNewcomerMentions: (left: string) => `Hasta 3 menciones hasta que pasen ${left}. Quita algunas para enviar.`,
  attachNewcomer: (left: string) => `Los archivos se desbloquean en ${left}`,

  // The moderation pack: a member's timeout, removing several members at once, the raid shortcut and the join guard.
  timeoutMember: "Aislar temporalmente",
  timeoutMemberTitle: (name: string) => `¿Aislar temporalmente a ${name}?`,
  timeoutMemberDetail: "No podrá enviar mensajes en este Space hasta que termine. Puedes acabarlo antes.",
  timeoutDurationLabel: "Duración",
  timeoutDuration: (durationMs: number): string => {
    switch (durationMs) {
      case 60_000:
        return "60 segundos";
      case 300_000:
        return "5 minutos";
      case 600_000:
        return "10 minutos";
      case 3_600_000:
        return "1 hora";
      case 86_400_000:
        return "1 día";
      case 604_800_000:
        return "1 semana";
      default:
        return `${Math.round(durationMs / 60_000)} minutos`;
    }
  },
  timeoutRemove: "Quitar aislamiento",
  timeoutRemoved: (name: string) => `${name} ya puede enviar mensajes.`,
  timeoutFailed: (name: string) => `No se pudo cambiar el aislamiento de ${name}`,
  memberTimedOut: (name: string) => `${name} está en aislamiento temporal.`,
  timedOutBadge: (left: string) => `Aislamiento · ${left}`,
  timeoutLeft: (left: { unit: "day" | "hour" | "minute" | "second"; value: number }) =>
    `${left.value} ${{ day: "d", hour: "h", minute: "min", second: "s" }[left.unit]}`,
  composerTimedOut: (until: string) => `Estás en aislamiento temporal hasta ${until}.`,
  composerOnboardingPending: "Termina la bienvenida para escribir",
  selectMembers: "Seleccionar miembros",
  selectMembersDone: "Terminar selección",
  selectionCount: (count: number) => (count === 1 ? "1 seleccionado" : `${count} seleccionados`),
  selectMemberLabel: (name: string) => `Seleccionar a ${name}`,
  massRemove: "Quitar",
  massRemoveTitle: (count: number) =>
    count === 1 ? "¿Quitar a 1 miembro de este Space?" : `¿Quitar a ${count} miembros de este Space?`,
  massBanTitle: (count: number) => (count === 1 ? "¿Banear a 1 miembro?" : `¿Banear a ${count} miembros?`),
  massRemoveConfirm: (count: number) => (count === 1 ? "Quitar a 1 miembro" : `Quitar a ${count} miembros`),
  massBanConfirm: (count: number) => (count === 1 ? "Banear a 1 miembro" : `Banear a ${count} miembros`),
  massRemoved: (count: number) => (count === 1 ? "1 miembro quitado." : `${count} miembros quitados.`),
  massBanned: (count: number) => (count === 1 ? "1 miembro baneado." : `${count} miembros baneados.`),
  massSkippedLine: (total: number, details: string) =>
    `${total} ${total === 1 ? "omitido" : "omitidos"}. ${details}`,
  massSkipReasons: {
    notAllowed: "No permitido",
    privileged: "Admins y moderadores",
    notMember: "Ya no son miembros",
    alreadyBanned: "Ya baneados",
  },
  raidLabel: "Banear entradas recientes",
  raidHint: "Banea a todos los que entraron en este tiempo. Útil durante un ataque.",
  raidWindow: (minutes: number) =>
    minutes < 60 ? `Últimos ${minutes} minutos` : minutes === 60 ? "Última hora" : `Últimas ${minutes / 60} horas`,
  raidAction: "Banear…",
  raidNone: "Nadie entró en ese tiempo.",
  raidBanTitle: (count: number) =>
    `¿Banear a ${count} ${count === 1 ? "persona que entró" : "personas que entraron"} hace poco?`,
  lockdownLabel: "Bloqueo",
  lockdownHint: "Mientras esté activado, se rechaza toda entrada nueva.",
  joinRateLabel: "Límite de entradas",
  joinRateHint: "Las entradas por encima del límite esperan aprobación.",
  joinRateChoice: (joins: number) => (joins === 0 ? "Desactivado" : `${joins} entradas`),
  joinRateWindowLabel: "Periodo del límite",
  joinRateWindowChoice: (minutes: number) =>
    minutes === 60 ? "1 hora" : minutes === 1 ? "1 minuto" : `${minutes} minutos`,

  // Roles and the Admin class (S36b, owner decision 30).
  adminBadge: "Administrador",
  memberRolesLabel: (name: string) => `Roles de ${name}`,
  moreRoles: (names: string) => `Más roles: ${names}`,
  memberMenuLabel: "Acciones de miembro",
  memberRolesMenu: "Roles",
  memberRoleFailed: (roleName: string) => `No se pudo cambiar ${roleName}`,
  manageRoles: "Gestionar roles",
  manageRolesLabel: (name: string) => `Gestionar roles de ${name}`,
  memberRolesEmpty: "Aún no hay roles. Crea uno en los ajustes del Space.",
  roleAssignTitle: (name: string, role: string) => `¿Dar ${role} a ${name}?`,
  roleAssignDetail: (role: string) => `Obtiene todos los permisos que conlleva ${role}.`,
  roleAssignConfirm: "Dar rol",
  roleRemoveTitle: (name: string, role: string) => `¿Quitar ${role} a ${name}?`,
  roleRemoveDetail: (role: string) => `Pierde todos los permisos que conlleva ${role}.`,
  roleRemoveConfirm: "Quitar rol",
  roleNotGrantableHint: "Tiene un permiso que tú no tienes.",
  roleUpdating: "Guardando…",
  makeAdmin: "Hacer administrador",
  makeAdminTitle: (name: string) => `¿Hacer administrador a ${name}?`,
  makeAdminDetail:
    "Los administradores tienen todos los permisos. Solo tú puedes quitárselos.",
  removeAdmin: "Quitar administrador",
  removeAdminTitle: (name: string) => `¿Quitar a ${name} como administrador?`,
  removeAdminDetail:
    "Solo conserva los permisos de sus roles y de los valores predeterminados de este Space.",
  // P-SPACE-AUTHZ section 4: a role manager cuts what a member still does with what a change took.
  // A member's person actions, for every reader.
  memberMessage: "Mensaje",
  memberAddFriend: "Añadir amigo",
  memberAddFriendSending: "Enviando solicitud…",
  memberBlock: "Bloquear…",
  memberUnblock: "Desbloquear…",
  memberRemoveFriend: "Quitar amigo…",
  // Ownership offer (ADR 0063): the owner offers the Space to another member; nothing moves until they accept.
  offerOwnership: "Ofrecer la propiedad",
  offerOwnershipEllipsis: "Ofrecer la propiedad…",
  offerOwnershipTitle: (space: string, name: string) => `¿Ofrecer ${space} a ${name}?`,
  offerOwnershipDetail: (_name: string) =>
    `Puede aceptar y convertirse en propietario. Hasta entonces sigues siendo el propietario; cuando acepte, perderás tus derechos de propietario y podrá quitarte el estado de administrador.`,
  offerInviteWarning:
    "Los enlaces y códigos de invitación que creaste dejan de funcionar después de que acepte, a menos que conserves el permiso para invitar personas.",
  offerContinue: "Continuar",
  offerConfirmTitle: (space: string) => `¿Ofrecer la propiedad de ${space}?`,
  offerConfirmDetail: (name: string) => `Nada cambia hasta que ${name} acepte.`,
  // The words before and after the quoted name the owner types (the Space's, else the heir's).
  offerTypeBefore: (_kind: "space" | "owner") => "Escribe",
  offerTypeAfter: (kind: "space" | "owner") =>
    kind === "space" ? "para ofrecerlo." : "para ofrecérselo.",
  offerDone: (name: string, space: string) => `Se ofreció ${space} a ${name}.`,
  offerRejected: "Solo el propietario puede ofrecer este Space, y solo a otro miembro.",
  memberNoLongerMember: (name: string) => `${name} ya no es miembro de este Space.`,
  offerSelf: "No puedes ofrecerte la propiedad de este Space.",
  offerStale: "La propiedad de este Space cambió mientras tanto.",
  offeredToWaiting: (name: string) => `Ofrecido a ${name}: esperando que acepte`,
  offerWithdraw: "Retirar",
  offerWithdrawn: "Oferta de propiedad retirada.",
  ownershipOfferFrom: (owner: string, space: string) =>
    `${owner} te ofreció la propiedad de ${space}`,
  ownershipAccept: "Aceptar la propiedad",
  ownershipAcceptTitle: (space: string) => `¿Aceptar la propiedad de ${space}?`,
  ownershipAcceptDetail:
    "La propiedad cambia de manos ahora. No puedes devolverla por tu cuenta.",
  ownershipAccepted: (space: string) => `Ahora ${space} es tuyo.`,
  ownershipDecline: "Rechazar",
  ownershipDeclined: "Oferta de propiedad rechazada.",
  rolesLoading: "Cargando roles…",
  rolesEmpty: "Aún no hay roles.",
  createRole: "Crear rol",
  createRoleTitle: "Crear un rol",
  editRoleLabel: (name: string) => `Editar ${name}`,
  editRoleTitle: (name: string) => `Editar ${name}`,
  deleteRole: "Eliminar",
  deleteRoleLabel: (name: string) => `Eliminar ${name}`,
  deleteRoleTitle: (name: string) => `¿Eliminar el rol ${name}?`,
  deleteRoleDetail: "Todos los que lo tienen pierden sus permisos. No se puede deshacer.",
  roleNameLabel: "Nombre del rol",
  roleNameRequired: "Escribe un nombre de rol.",
  roleNameInvalid: "Usa un nombre más corto sin caracteres especiales.",
  roleMemberCount: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? "1 miembro" : `${count} miembros`;
  },
  rolePermissionSummary: (labels: readonly string[], more: number): string => {
    if (labels.length === 0) return "Sin permisos";
    const named = labels.join(", ");
    return more > 0 ? `${named} y ${more} más` : named;
  },
  permissionNotHeldHint: "No tienes este permiso, así que no puedes concederlo.",
  roleAllPermissions: "Todos los permisos",
  roleAllPermissionsDetail: "Selecciona todos los permisos. Solo el propietario del Space puede nombrar administradores.",
  roleMaskRestrictedTitle: "No se puede guardar el rol",
  roleMaskRestricted: "Para guardar, quita los permisos seleccionados que no tengas o pide a alguien que los tenga.",
  roleAllPermissionsNotHeld: "Necesitas todos los permisos para usar este atajo.",
  permissionGroupLabel: (group: "general" | "voice" | "moderation" | "management"): string => {
    switch (group) {
      case "general":
        return "General";
      case "voice":
        return "Voz";
      case "moderation":
        return "Moderación";
      case "management":
        return "Gestión";
    }
  },
  permissionLabel: (permission: ScopedPermission): string => {
    switch (permission) {
      case "add_reactions":
        return "Añadir reacciones";
      case "attach_files":
        return "Adjuntar archivos";
      case "view_channel":
        return "Ver canales";
      case "send_message":
        return "Enviar mensajes";
      case "join_voice":
        return "Unirse a voz";
      case "speak":
        return "Hablar";
      case "stream":
        return "Emitir";
      case "use_soundboard":
        return "Usar el panel de sonidos";
      case "delete_others_messages":
        return "Eliminar mensajes de otros";
      case "kick":
        return "Quitar miembros";
      case "ban":
        return "Banear miembros";
      case "unban":
        return "Readmitir miembros";
      case "invite":
        return "Invitar personas";
      case "install_app":
        return "Instalar apps";
      case "manage_channels":
        return "Gestionar canales";
      case "manage_expressions":
        return "Gestionar expresiones";
      case "manage_roles":
        return "Gestionar roles";
      case "manage_sounds":
        return "Gestionar sonidos";
      case "manage_space":
        return "Gestionar el Space";
      case "mirror_space":
        return "Hacer espejo de este Space";
      case "edit_info":
        return "Editar los detalles del Space";
      case "moderate_members":
        return "Aislar temporalmente a miembros";
      case "moderate_messages":
        return "Moderar mensajes";
      case "pin_messages":
        return "Fijar mensajes";
      case "create_threads":
        return "Crear hilos";
      case "send_in_threads":
        return "Escribir en hilos";
      case "manage_threads":
        return "Gestionar hilos";
    }
  },

  // Private, read-only and announcement channels (S36c, owner decisions 32 and 34).
  privateChannel: "Canal privado",
  channelGranteesLegend: "Quién puede leer y escribir",
  granteeEveryone: "Todos",
  granteeDeletedRole: "Rol eliminado",
  granteeYou: (name: string) => `${name} (tú)`,
  channelModeLabel: (mode: "read_write" | "read_only"): string =>
    mode === "read_write" ? "Leer y escribir" : "Solo lectura",
  readOnlyChannelNote: "Puedes leer este canal pero no publicar en él.",
  channelSettings: "Ajustes del canal",
  channelSettingsTitle: (channelName: string) => `Ajustes de #${channelName}`,
  channelAccessHeading: "Acceso",
  channelAccessLoading: "Cargando acceso…",
  channelAccessPrivateNote:
    "Privado: solo estas personas, el propietario y los administradores pueden leerlo.",
  channelAccessOpenNote: "Todos los miembros pueden leer este canal.",
  revokeAccess: "Quitar",
  revokeAccessLabel: (name: string) => `Quitar el acceso a ${name}`,
  revokeAccessTitle: (name: string) => `¿Quitar el acceso a ${name}?`,
  revokeAccessDetail:
    "Pierde el acceso a menos que un rol o el estado de administrador aún lo permita.",
  addAccessHeading: "Añadir acceso",
  addAccessGranteeLabel: "Miembro o rol",
  addAccessGranteePlaceholder: "Elige a quién…",
  addAccessGranteeRequired: "Elige un miembro o un rol.",
  addAccessModeLabel: "Permiso",
  addAccess: "Añadir",
  addAccessNoneLeft: "Todos los que se podrían añadir ya tienen acceso.",
  addAccessRule: "Añadir regla",
  editAccessLabel: (name: string) => `Editar el acceso de ${name}`,
  editAccessTitle: (name: string) => `Acceso de ${name}`,
  saveAccess: "Guardar",
  editAccessNeedsAnotherGrant: "Mantén otra regla de acceso para ti antes de editar esta regla.",
  addAccessHistoryLabel: "Puede ver mensajes anteriores",

  // A channel's permission rules (7f): what a role or everyone may add, attach, pin or stream here.
  channelPermissionsHeading: "Permisos",
  channelPermissionsLoading: "Cargando permisos…",
  channelPermissionsEmpty: "Sin reglas. Los miembros usan los permisos del Space aquí.",
  addPermissionRuleHeading: "Añadir regla de permiso",
  permissionRuleTargetLabel: "Rol o todos",
  permissionRuleTargetRequired: "Elige un rol o todos.",
  editPermissionRuleLabel: (name: string) => `Editar los permisos de ${name}`,
  editPermissionRuleTitle: (name: string) => `Permisos de ${name}`,
  permissionChoiceLabel: (choice: "inherit" | "allow" | "deny"): string => {
    switch (choice) {
      case "inherit":
        return "Predeterminado";
      case "allow":
        return "Permitir";
      case "deny":
        return "Denegar";
    }
  },
  permissionRuleAllowed: (labels: string) => `Permitir: ${labels}`,
  permissionRuleDenied: (labels: string) => `Denegar: ${labels}`,
  removePermissionRule: "Quitar",
  removePermissionRuleLabel: (name: string) => `Quitar la regla de ${name}`,
  removePermissionRuleTitle: (name: string) => `¿Quitar la regla de ${name}?`,
  removePermissionRuleDetail: "Los permisos de este canal vuelven a lo que da el Space.",
  removeCategoryPermissionRuleDetail: "Los permisos de esta categoría vuelven a lo que da el Space.",
  categoryPermissionsTitle: (name: string) => `Permisos de ${name}`,
  categoryPermissionsEmpty: "Sin reglas. Los canales sincronizados con esta categoría usan los permisos del Space.",
  // A channel's standing against its category's permissions (synced or its own).
  syncWithCategory: "Sincronizar con la categoría",
  syncWithCategoryTitle: (channel: string, category: string) => `¿Sincronizar #${channel} con ${category}?`,
  syncWithCategoryDetail: "Las reglas de permisos propias del canal se reemplazan por las de la categoría.",
  syncWithCategoryConfirm: "Sincronizar",
  syncedWithCategoryToast: "Sincronizado con la categoría",
  permissionsSyncedWith: (category: string) => `Sincronizado con ${category}`,
  permissionsFollowTip: "Un canal sigue a una categoría solo después de que la apliques. Moverlo no cambia nada.",
  permissionsFollows: (name: string, archived: boolean): string => (archived ? `Sigue a ${name} (eliminada)` : `Sigue a ${name}`),
  keepOwn: "Mantener como propios",
  keepOwnTitle: (channel: string) => `¿Mantener los permisos de #${channel} como propios?`,
  keepOwnDetail: "Nada cambia para los miembros ahora. Los cambios posteriores en la categoría dejan de llegar al canal.",
  keptOwnToast: "Los permisos ahora son propios del canal",
  moveSyncTitle: (category: string) => `¿Aplicar los ajustes de ${category}?`,
  moveSyncDetail: "Mover un canal nunca cambia quién puede hacer qué. Aplica los ajustes de la categoría o mantén los permisos del canal tal como están.",
  moveKeepPermissions: "Mantener permisos",
  permissionsOwn: "Permisos propios",
  attachFilesNotAllowed: "No puedes adjuntar archivos en este canal.",

  copyLink: "Copiar enlace",
  copied: "Copiado",
  copyFailed: "No se pudo copiar al portapapeles.",

  joinWithLink: "Unirse con un código o enlace",
  joinWithLinkTitle: "Unirse a un Space",
  joinPreviewInviteOnly: "Este Space requiere una invitación personal.",
  // The join screen's preview notice: the preview loads only when asked; Join never waits for it.
  joinPreviewNotice: {
    loading: "Cargando Space…",
    failed: "No se pudo cargar la vista previa. Aun así puedes unirte.",
    previewsOff: "Las vistas previas de enlaces están desactivadas en Ajustes, así que no se cargan los detalles del Space. Aun así puedes unirte.",
    privateMode: "El modo privado está activado, así que no se carga ninguna vista previa. Aun así puedes unirte.",
    stillJoin: "Aun así puedes unirte.",
    retry: "Reintentar",
  },
  spaceFull: "Este Space está lleno",
  joinLinkRequired: "Introduce un código de invitación o pega un enlace.",
  joinDisplayNameLabel: "Nombre para el propietario",
  joinDisplayNameHint: "Solo se muestra si unirse necesita la aprobación del propietario.",
  joinNoteLabel: "Nota para el propietario",
  joinNoteTooLong: "Esta nota es demasiado larga.",
  joinHistoryLabel: "Historial",
  joinHistoryLast7Days: "7 días",
  joinHistoryLast30Days: "30 días",
  joinHistoryLast90Days: "90 días",
  joinHistoryAll: "Todo",
  join: "Unirse",
  joining: "Uniéndose…",
  close: "Cerrar",

  // Join policy, join link and requests (S7b2c, brief item 3, owner decision 23).
  spaceSettings: "Ajustes del Space",
  mirrorOnDevice: "Hacer espejo en este dispositivo",
  mirrorBadge: "Espejo",
  mirrorBadgeHelp: "Mantiene disponibles el historial y los archivos de este Space.",
  mirrorIndicator: "Este dispositivo mantiene este Space disponible para los demás",
  mirrorEnable: "Activar espejo",
  mirrorHelp: "Mantiene aquí el historial y los archivos de este Space para los miembros. Yappers debe seguir en marcha.",
  mirrorNotSaved: "El ajuste de espejo no se guardó. Inténtalo de nuevo.",
  grantBotMirror: "Permitir que este bot replique el Space",
  mirrorRole: "Replicar Space",
  mirrorSpacePermissionDescription: "Puede guardar una copia completa de este Space y compartirla con los miembros.",
  mirrorNotPermitted: "Tu rol no permite hacer espejo de este Space.",
  mirrorRevoked: "El espejo se detuvo: tu rol ya no lo permite.",
  mirrorLimit: "Límite de almacenamiento",
  mirrorLimitUnlimited: "Ilimitado",
  mirrorLimitCustom: "Personalizado",
  mirrorLimitCustomLabel: "Límite personalizado",
  mirrorLimitCustomRange: "Al menos 1 GB",
  mirrorUsage: (held: string, limit: string): string => `${held} de ${limit} en este dispositivo`,
  mirrorUsageUnlimited: (held: string): string => `${held} en este dispositivo (ilimitado)`,
  mirrorAtLimit: "Límite de espejo alcanzado: no se guardan archivos nuevos para este Space.",
  mirrorOffTitle: "¿Desactivar el espejo?",
  mirrorOffHelp: "Este dispositivo deja de guardar y compartir el historial y los archivos de este Space.",
  mirrorTurnOff: "Desactivar espejo",
  mirrorFreeKept: (size: string): string => `Borrar también los ${size} guardados para este Space`,
  mirrorFreed: (size: string): string => `Se borraron los ${size} guardados para este Space.`,
  mirrorPausedDiskFull: "Espejo en pausa: este disco está casi lleno.",
  wakerOnDevice: "Despertar a los miembros dormidos",
  wakerHelp: "Envía un aviso sin contenido por el buzón de cada miembro dormido mientras este dispositivo está abierto.",
  wakerNotSaved: "El interruptor de aviso no se guardó. Inténtalo de nuevo.",
  wakerNotPermitted: "Tu rol no permite despertar a los miembros de este Space.",
  keysNeedUpdate: "Las claves no se rotan tras las expulsiones aquí hasta que actualices Yappers. Actualiza o pide al propietario que las rote.",
  settingsPanelTitle: "Ajustes del Space",
  joinPolicyHeading: "Quién puede unirse",
  joinPolicyLoading: "Cargando la política de unión…",
  joinPolicyLabel: (policy: "invite_only" | "approval" | "open"): string => {
    switch (policy) {
      case "invite_only":
        return "Solo con invitación";
      case "approval":
        return "Enlace y aprobación";
      case "open":
        return "Cualquiera con un enlace";
    }
  },
  joinLinkCreate: "Crear enlace para unirse",
  joinSettingsOpen: "Ajustes para unirse",
  joinLinkCreating: "Creando enlace para unirse…",
  joinLinkUnavailable: "Configura la política para permitir enlaces antes de crear uno.",
  // Join links as records (6e E1): their own expiry, use limit and approval.
  joinLinkExpiryLabel: "Caduca tras",
  joinLinkExpiry: (lifetimeMs: number | null): string => {
    const rules = new Intl.PluralRules("es-ES");
    if (lifetimeMs === null) return "Nunca";
    const hours = lifetimeMs / 3_600_000;
    if (hours < 1) {
      const minutes = Math.round(hours * 60);
      return rules.select(minutes) === "one" ? "1 minuto" : `${minutes} minutos`;
    }
    if (hours < 24) return rules.select(hours) === "one" ? "1 hora" : `${hours} horas`;
    const days = hours / 24;
    return rules.select(days) === "one" ? "1 día" : `${days} días`;
  },
  joinLinkUsesLabel: "Usos máximos",
  joinLinkUses: (uses: number | null): string => {
    const rules = new Intl.PluralRules("es-ES");
    return uses === null ? "Sin límite" : rules.select(uses) === "one" ? "1 uso" : `${uses} usos`;
  },
  joinLinkApprovalLabel: "Aprobar cada solicitud",
  joinLinksHeading: "Enlaces activos",
  joinLinksLoading: "Cargando enlaces…",
  joinLinkUsed: (uses: number, maxUses: number | null): string => {
    const rules = new Intl.PluralRules("es-ES");
    return maxUses === null
      ? rules.select(uses) === "one" ? `Usado ${uses} vez` : `Usado ${uses} veces`
      : `${uses} de ${maxUses} usos`;
  },
  joinLinkLeft: (remaining: Remaining | null): string => {
    if (remaining === null) return "Sin caducidad";
    const rules = new Intl.PluralRules("es-ES");
    switch (remaining.unit) {
      case "expired":
        return "Caducado";
      case "minutes":
        return `${remaining.count} min restantes`;
      case "hours":
        return `${remaining.count} h restantes`;
      case "days":
        return rules.select(remaining.count) === "one"
          ? `${remaining.count} día restante`
          : `${remaining.count} días restantes`;
    }
  },
  joinLinkStopped: "Ya no funciona",
  joinLinkNeedsApproval: "Aprobación",
  joinLinkOtherDevice: "Creado en otro dispositivo",
  joinLinkCopyLabel: (index: number): string => `Copiar enlace ${index}`,
  joinLinkRevoke: "Revocar",
  joinLinkRevokeLabel: (index: number): string => `Revocar enlace ${index}`,
  joinLinkRevokeTitle: "¿Revocar este enlace?",
  joinLinkRevokeDetail: "Nadie podrá unirse con él después.",
  joinLinkRevokeConfirm: "Revocar enlace",
  joinSurge: (joins: number, until: string): string =>
    `Posible oleada: ${joins} uniones en la última hora. Las uniones por enlace necesitan aprobación hasta ${until}.`,

  // New member history policy (S35d, owner decision 55).
  historyPolicyHeading: "Historial de mensajes",
  historyPolicyLoading: "Cargando ajuste de historial…",
  historyPolicyLabel: "Mostrar historial a miembros nuevos",
  historyPolicyHint: "Desactivado: los miembros nuevos solo ven los mensajes posteriores a su unión.",

  joinRequestsLoading: "Cargando solicitudes…",
  joinRequestsErrorTitle: "Solicitudes no disponibles",
  joinRequestsEmpty: "No hay solicitudes pendientes.",
  joinRequestsRefused: (count: number, when: string | null): string => {
    const rules = new Intl.PluralRules("es-ES");
    const base = rules.select(count) === "one"
      ? "Se rechazó 1 solicitud porque la lista estaba llena."
      : `Se rechazaron ${count} solicitudes porque la lista estaba llena.`;
    return when === null ? base : `${base} La última ${when}.`;
  },
  joinRequestUnnamed: "Alguien",
  approveRequest: "Aprobar",
  denyRequest: "Denegar",
  // #35: the requests this device sent, in the Spaces list; #36: the requests an approver sees.
  pendingJoinsTitle: "Solicitudes enviadas",
  pendingJoinWaiting: "Esperando aprobación",
  pendingJoinWaitingForMember: "Esperando a un miembro",
  pendingJoinDeclined: "Solicitud rechazada",
  pendingJoinHoverWaiting: "Esperando a que alguien te deje entrar",
  pendingJoinHoverWaitingForMember: "Esperando a que un miembro se conecte para dejarte entrar",
  pendingJoinHoverDeclined: "Tu solicitud fue rechazada",
  pendingJoinUnnamed: "Un Space",
  pendingJoinCancel: "Cancelar solicitud",
  pendingJoinDismiss: "Descartar",
  pendingJoinCancelTitle: (name: string) => `¿Cancelar tu solicitud para unirte a ${name}?`,
  pendingJoinCancelDescription: "Puedes volver a preguntar con el mismo código o enlace.",
  joinRequestSent: "Solicitud enviada",
  joinRequestSentDetail: "El Space aparece en tu lista mientras espera aprobación.",
  joinQueued: "Unión en cola",
  joinQueuedDetail: "Volveremos a preguntar cuando un miembro se conecte.",
  joinDeclined: (name: string) => `${name} rechazó tu solicitud`,
  openSpace: "Abrir",
  joinRequestsReview: "Revisar",
  joinRequestsTitle: "Solicitudes para unirse",
  joinRequestsCount: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? "1 solicitud para unirse" : `${count} solicitudes para unirse`;
  },
  approveAllRequests: (count: number) => `Aprobar todas (${count})`,
  approveAllTitle: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? "¿Aprobar 1 solicitud?" : `¿Aprobar ${count} solicitudes?`;
  },
  approveAllDescription: "Cada persona se une ahora al Space.",
  // #52: the person-or-role picker.
  searchPersonOrRolePlaceholder: "Buscar personas o roles",
  searchPersonPlaceholder: "Buscar personas",
  searchPersonHint: "Escribe un nombre para encontrar personas.",
  searchingMembers: "Buscando…",
  searchMembersFailed: "No se pudieron cargar los resultados. Inténtalo de nuevo.",
  searchNoMatch: "No hay coincidencias.",
  searchShowMore: "Mostrar más",
  removeGrantee: (name: string) => `Quitar a ${name}`,

  // Space avatar (S7b2c, brief item 4, owner decision 22).
  spaceAvatarLabel: (name: string) => `Icono de ${name}`,
  setAvatar: "Configurar icono",
  changeAvatar: "Cambiar icono",
  removeAvatar: "Quitar icono",

  // Categories and channel ordering (S7b2c, brief item 5).
  manageCategories: "Gestionar categorías",
  manageCategoriesTitle: "Gestionar categorías",
  newCategoryNameLabel: "Nombre de la categoría nueva",
  categoryNameRequired: "Escribe un nombre de categoría.",
  createCategory: "Crear categoría",
  categoriesEmpty: "Aún no hay categorías.",
  categoryChannelCount: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? "1 canal" : `${count} canales`;
  },
  archiveCategory: "Archivar",
  moveChannelUp: "Mover canal hacia arriba",
  moveChannelDown: "Mover canal hacia abajo",
  moveChannelToCategory: "Mover a la categoría",

  // Text and voice channels (plan slice V9, owner decision 43); the type cards' own words are in
  // `createForms` (`channelKindLabel`).
  channelTypeLegend: "Tipo de canal",

  // The Spaces route rebuilt on the shell (plan 7.9, design-system 10.2 and 10.8).
  noSpacesNavNote: "Los Spaces que crees o a los que te unas aparecen en el selector.",
  pickChannelTitle: "Elige un canal",
  noChannelsTitle: "Aún no hay canales",
  channelMissingTitle: "Este canal no está aquí",
  channelMissingDescription: "Se eliminó o ya no tienes acceso.",
  spaceDepartedTitle: "Ya no eres miembro",
  invitePeople: "Invitar a personas",
  markAllRead: "Marcar todo como leído",
  markAllReadFailed: "No se pudo marcar el Space como leído.",
  spaceMenu: (name: string) => `${name}: menú`,
  changeBackdrop: "Cambiar fondo…",
  backdropTitle: (name: string) => `Fondo de ${name}`,
  backdropDescription: "Solo en este dispositivo.",
  backdropLegend: "Fondo",
  backdropSave: "Guardar fondo",
  optional: "Opcional",
  channelActions: (channelName: string) => `Acciones de #${channelName}`,
  moveFailed: (channelName: string) => `No se pudo mover #${channelName}`,
  privateLabel: "Privado",
  readOnlyLabel: "Solo lectura",
  timelineDegradedTitle: "No se pudo actualizar el canal",
  removedMemberMayRead: "Un miembro expulsado aún puede leer mensajes nuevos aquí hasta que un administrador esté en línea.",
  channelStartLine: "Este es el inicio del canal.",
  channelStartDivider: (channelName: string) => `Inicio de #${channelName}`,
  groupStartDivider: (groupName: string) => `Inicio de ${groupName}`,
  groupStartWelcome: (groupName: string) => `Te damos la bienvenida a ${groupName}`,
  groupStartLine: "Este es el inicio del grupo.",
  authorYou: "Tú",
  today: "Hoy",
  yesterday: "Ayer",
  jumpToNewest: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    if (count === 0) return "Ir a lo más reciente";
    return rules.select(count) === "one" ? "1 mensaje nuevo" : `${count} mensajes nuevos`;
  },
  newMessagesDivider: "Mensajes nuevos",
  newMessageAnnouncement: (name: string, text: string) => `${name}: ${text}`,
  olderFailed: "No se pudieron cargar mensajes anteriores.",
  newerFailed: "No se pudieron cargar mensajes más recientes.",
  messageActions: "Acciones del mensaje",
  copyText: "Copiar texto",
  deleteMessageTitle: "¿Eliminar este mensaje?",
  deleteMessageDetail: (channelName: string) =>
    `Se elimina para todos en #${channelName}.`,
  deleteFailed: "No se pudo eliminar el mensaje",

  // Polls.
  pollCreate: "Crear encuesta",
  pollQuestion: "Pregunta",
  pollOption: "Opción",
  pollAddOption: "Añadir opción",
  pollRemoveOption: "Quitar opción",
  pollSingleChoice: "Opción única",
  pollMultipleChoice: "Opción múltiple",
  pollShowVoters: "Mostrar quién votó",
  pollShowVotersNote: "Desactivado muestra solo los recuentos. Los votos siguen firmados, así que los miembros que inspeccionen pueden ver quién votó.",
  pollCountsOnly: "Solo recuentos",
  pollNoEnd: "Sin fin",
  pollOneHour: "1 hora",
  pollOneDay: "1 día",
  pollThreeDays: "3 días",
  pollOneWeek: "1 semana",
  pollVotes: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? "1 voto" : `${count} votos`;
  },
  pollVoters: "Votantes",
  pollEnded: "Finalizada",
  pollEnd: "Finalizar encuesta",
  pollEndTitle: "¿Finalizar esta encuesta?",
  pollEndDetail: "Nadie podrá votar después. Los resultados siguen visibles.",
  pollFailed: "No se pudo actualizar la encuesta",
  pollCreateFailed: "No se pudo crear la encuesta",
  pollVotersLoading: "Cargando votantes…",
  pollVotersEmpty: "Aún nadie ha elegido esta opción.",
  pollLoadMore: "Cargar más",
  pollVotersFailed: "No se pudieron cargar los votantes.",
  pollOptionAria: (option: string, count: number, percent: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return `${option}, ${rules.select(count) === "one" ? "1 voto" : `${count} votos`}, ${percent} por ciento`;
  },
  pollEndsIn: (label: string) => `Termina en ${label}`,
  pollCreateAction: "Crear",
  pollCounter: (used: number, max: number) => `${used}/${max}`,

  // Reactions and pins (S42d).
  reactionsLabel: "Reacciones",
  addReaction: "Añadir reacción",
  reactionPickerLabel: "Elige una reacción",
  reactionChipLabel: (emoji: string, count: number, mine: boolean) => {
    const rules = new Intl.PluralRules("es-ES");
    return `${emoji} ${rules.select(count) === "one" ? "1 reacción" : `${count} reacciones`}${mine ? ", incluida la tuya" : ""}`;
  },
  reactorsLoading: "Cargando quién reaccionó…",
  reactorsFailed: "No se pudo cargar quién reaccionó.",
  reactors: (names: readonly string[], more: number, emoji: string) =>
    `${names.join(", ")}${more > 0 ? ` y ${more} más` : ""} reaccionaron con ${emoji}`,
  reactionFailed: "No se pudo actualizar tu reacción",
  pinMessage: "Fijar mensaje",
  unpinMessage: "Dejar de fijar",
  pinnedMarker: "Fijado",
  pinFailed: "No se pudo fijar el mensaje",
  unpinFailed: "No se pudo dejar de fijar el mensaje",
  pinnedMessages: "Mensajes fijados",
  pinnedPanelTitle: (channelName: string) => `Fijados en #${channelName}`,
  pinnedListLabel: (channelName: string) => `Mensajes fijados en #${channelName}`,
  pinnedClose: "Cerrar mensajes fijados",
  pinnedLoading: "Cargando mensajes fijados…",
  pinnedErrorTitle: "No se pudieron cargar los mensajes fijados",
  pinnedEmpty: "Aún no hay mensajes fijados en este canal.",
  pinnedMore: "Mostrar más",
  pinnedLoadingMore: "Cargando más mensajes fijados…",
  pinnedMoreFailed: "No se pudieron cargar más mensajes fijados.",
  messageSentDescription: "En este dispositivo; aún no entregado a nadie",
  messageDeliveredDescription: "Entregado a un dispositivo de otra persona",
  counter: (value: string, max: string) => `${value} / ${max}`,
  sendFailed: (reason: string) => reason.includes("Detail code:") || reason.includes("Ayrıntı kodu:") ? reason : `No se pudo enviar. ${reason}`,
  sent: "Enviado",
  // A message the send queue still holds (MC3 finding F2).
  messageQueued: "Esperando para enviar",
  messageSending: "Enviando",
  messageNotSent: "No enviado",
  discardMessage: "Descartar",
  editingMessage: "Editando mensaje",
  keyEscape: "Esc",
  keyEnter: "Intro",
  editHintCancel: "para cancelar,",
  editHintSave: "para guardar",
  editedMessageDeleted: "Este mensaje se eliminó",
  composerLabel: (channelName: string) => `Mensaje para #${channelName}`,
  searchClear: "Limpiar búsqueda",
  searchResultsTitle: (channelName: string) => `Resultados en #${channelName}`,
  searchResultCount: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? "1 resultado" : `${count} resultados`;
  },
  searchNoneYet: "Aún no hay coincidencias. Los mensajes antiguos quedan por buscar.",
  searchNoMore: "No hay más resultados",
  searchMoreFailed: "No se pudieron cargar más resultados.",
  searchJumpFurther: "Este mensaje está más atrás que el historial cargado.",
  searchKeepLoading: "Seguir cargando",
  searchJumpMissing: "Este mensaje ya no está en el historial del canal.",
  searchJumpFailed: "No se pudieron cargar mensajes anteriores. Inténtalo de nuevo.",
  // Messages from someone the reader blocked (plan slice S40): collapsed until shown.
  blockedMessages: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one"
      ? "1 mensaje de alguien a quien bloqueaste"
      : `${count} mensajes de alguien a quien bloqueaste`;
  },
  blockedShow: "Mostrar",
  blockedHide: "Ocultar",
  spaceMenuUnnamed: "Menú del Space",
  channelMoved: (channelName: string) => `Se movió #${channelName}`,
  emptyChannelWelcome: (channelName: string) => `Te damos la bienvenida a #${channelName}`,
  emptyChannelText: "Este es el inicio del canal.",
  emptyChannelCaption: "Aún no hay mensajes. Saluda.",
  attachmentSavedOffline: "En el dispositivo",

  errorMessage: (code: string | null): string => commandErrorMessage("en", code, "scopedSpaces.errorMessage"),
} as const;
