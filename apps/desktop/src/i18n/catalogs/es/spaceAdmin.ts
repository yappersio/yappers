// Catalog of Spaces management (design-system 10.4 to 10.7): members, roles,
// moderation, invites, Space and channel settings. New and moved keys only;
// the old ones stay in scopedSpaces until P3-z. Owned by P4.

import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";

export const spaceAdminMessages = {
  moderationLog: {
    title: "Registro de moderación",
    description: "Acciones de moderación vistas en este dispositivo.",
    refresh: "Actualizar",
    loading: "Leyendo registros locales…",
    unavailable: "No puedes ver el historial de moderación.",
    failed: "No se pudo leer el historial de moderación.",
    emptyPage: "No hay registros visibles en esta página.",
    partial: "Solo se muestra parte del historial. Puede haber más.",
    stale: "Puede que hayan llegado registros nuevos. Actualiza para empezar de nuevo.",
    next: "Siguientes registros",
    captured: "Leído en este dispositivo",
    authorTime: "Hora indicada por el autor",
    account: "Cuenta",
    targetAccount: "Cuenta destino",
    channel: "Canal",
    targetRecord: "ID del registro destino",
    role: "Rol",
    record: "ID del registro",
    statuses: {
      effective: "Vigente",
      without_effect: "Sin efecto",
      held: "Retenido"
    },
    reasons: {
      rules_without_effect: "Las reglas actuales no dan efecto a este registro.",
      awaiting_evidence: "Retenido hasta que lleguen los detalles que faltan.",
      invalid_target: "El destino no cumple las reglas de esta acción."
    },
    void: "Deshacer",
    voidTitle: "¿Deshacer este cambio?",
    voidDetail: "Todo lo que quitó este cambio vuelve para todos los miembros, como si nunca hubiera ocurrido.",
    voidConfirm: "Deshacer cambio",
    actions: {
      message_deleted: "Eliminación de mensaje",
      member_kicked: "Expulsión de miembro",
      member_banned: "Baneo de miembro",
      member_unbanned: "Readmisión de miembro",
      space_updated: "Cambio de ajustes del Space",
      space_archived: "Space archivado o restaurado",
      channel_created: "Creación de canal",
      channel_updated: "Cambio de ajustes del canal",
      channel_archived: "Canal archivado o restaurado",
      channel_access_changed: "Cambio de acceso al canal",
      category_created: "Creación de categoría",
      category_updated: "Cambio de categoría",
      category_archived: "Categoría archivada o restaurada",
      role_created: "Creación de rol",
      role_updated: "Cambio de rol",
      role_deleted: "Eliminación de rol",
      role_assigned: "Asignación de rol",
      role_unassigned: "Retirada de rol",
      admin_appointed: "Nombramiento de administrador",
      admin_removed: "Retirada de administrador",
      ownership_offered: "Oferta de propiedad",
      ownership_accepted: "Propiedad aceptada",
      ownership_offer_closed: "Oferta de propiedad cerrada",
      word_filter_changed: "Cambio del filtro de palabras",
      member_purged: "Eliminación de mensajes de un miembro",
      content_pruned: "Eliminación de mensajes antiguos",
      slow_mode_set: "Cambio del modo lento",
      new_member_wait_set: "Cambio de la espera de miembros nuevos",
      sound_added: "Sonido añadido",
      sound_updated: "Cambio de sonido",
      sound_removed: "Sonido quitado",
      permissions_changed: "Cambio de permisos",
      loss_voided: "Cambio deshecho por el propietario",
      member_timed_out: "Aislamiento de miembro",
      member_timeout_lifted: "Aislamiento levantado",
      space_locked_down: "Cambio de bloqueo",
      join_guard_set: "Cambio del límite de entradas",
      onboarding_set: "Cambio de la bienvenida",
      onboarding_disabled: "Bienvenida desactivada",
      unknown: "Cambio"
    },
    timedOutUntil: (until: string) => `Aislamiento hasta ${until}`,
    joinGuardLine: (joins: number, minutes: number) =>
      joins === 0 ? "Límite de entradas desactivado" : `Máximo ${joins} entradas cada ${minutes} minutos`,
    count: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${count} registro en esta página` : `${count} registros en esta página`;
    },
  },
  // Members panel: titles and counts, in each concept's words.
  membersTitle: "Miembros",
  hereNowTitle: "Aquí ahora",
  peersTitle: "Conexiones",
  spaceKicker: "Space",
  membersCount: (total: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(total) === "one" ? "1 miembro" : `${total} miembros`;
  },
  totalCount: (total: number) => `${total} en total`,
  onlineOf: (online: number, total: number) => `${online} de ${total}`,
  onlineAndTotal: (online: number, total: number) => `${online} en línea · ${total} en total`,
  ofTotalOnline: (total: number) => `de ${total} en línea`,
  onlineCaps: "En línea",
  membersCaps: "Miembros",
  sections: {
    all: "Miembros",
    online: "En línea",
    hereNow: "Aquí ahora",
    away: "Ausente",
    offline: "Sin conexión",
    direct: "Directa",
    relayed: "Por retransmisión",
    reachable: "En línea",
  },
  // Rows: what presence proved, and this device's path.
  you: "Tú",
  youSuffix: "(tú)",
  youTag: "Tú",
  ownStatusHidden: "Estado oculto",
  online: "En línea",
  offline: "Sin conexión",
  lastSeen: (ago: string) => `Visto por última vez ${ago}`,
  lastSeenNow: "Visto por última vez ahora mismo",
  lastSeenNowShort: "ahora",
  pathDirect: "directa",
  pathRelayed: "por retransmisión",
  linkDirect: "Directa",
  linkRelay: "Retransmisión",
  rtt: (ms: number) => `${ms} ms`,
  // Finding a member (Aperture).
  findMember: "Buscar un miembro",
  findClose: "Dejar de buscar",
  findClear: "Limpiar",
  findPlaceholder: "Nombre",
  findNone: "Ningún miembro tiene ese nombre.",
  onlyYou: "Solo estás tú aquí. Invita a personas desde el menú del Space.",
  moderationUnavailable: "Las acciones de miembro no están disponibles",
  // Feet.
  offlineCount: (count: number) => `${count} sin conexión`,
  offlineReach: "Los mensajes les llegan cuando vuelven",
  showAll: (total: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(total) === "one" ? "Mostrar el único miembro" : `Mostrar los ${total} miembros`;
  },
  showHereNow: "Mostrar quién está aquí",
  botsCount: (count: number) => (count === 1 ? "1 bot" : `${count} bots`),
  membersBreakdown: (total: number, people: number, bots: number) => {
    const rules = new Intl.PluralRules("es-ES");
    const members = rules.select(total) === "one" ? "1 miembro" : `${total} miembros`;
    const persons = rules.select(people) === "one" ? "1 persona" : `${people} personas`;
    return `${members} (${persons} · ${bots === 1 ? "1 bot" : `${bots} bots`})`;
  },
  spaceIdLabel: "ID del Space",
  linkedPeers: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    if (count === 0) return "No hay enlaces activos ahora mismo";
    return rules.select(count) === "one" ? "Conectado con 1 persona" : `Conectado con ${count} personas`;
  },
  directCount: (count: number) => `${count} directas`,
  relayedCount: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? "1 por retransmisión" : `${count} por retransmisión`;
  },
  shelfNote: (direct: number, relayed: number) =>
    `Directas: ${direct}; por retransmisión: ${relayed}.`,
  waitingForPeers: "Esperando a miembros.",
  waitingForPeersDetail: (space: string) =>
    space.length > 0 ? `No se puede contactar con nadie de ${space} ahora mismo.` : "No se puede contactar con nadie ahora mismo.",
  // Moderation.
  banTypePrompt: (name: string) => `Escribe ${name} para banear a esta persona.`,
  // Space settings.
  sectionTitles: {
    space: "Space",
    categories: "Categorías",
    joining: "Unirse",
    requests: "Solicitudes para unirse",
    history: "Historial",
    expressions: "Expresiones",
    roles: "Roles",
    moderation: "Moderación",
    safety: "Seguridad",
    members: "Miembros",
    sounds: "Sonidos",
    onboarding: "Bienvenida",
  },
  // Space settings > Members: who owns the Space, and the owner's transfer.
  ownerLabel: "Propietario",
  membersLoading: "Cargando miembros…",
  transferLabel: "Nuevo propietario",
  transferHint: "Confirmas dos veces antes de que cambie nada.",
  transferPickRequired: "Elige un miembro de la lista.",
  offerNobody: "No hay nadie más en este Space a quien ofrecérselo.",
  backdropLabel: "Fondo",
  backdropHint: "Solo en este dispositivo.",
  removeAvatarTitle: "¿Quitar el avatar del Space?",
  removeAvatarDetail: "Todos verán el arte generado del Space en su lugar.",
  categoriesCount: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? "1 categoría" : `${count} categorías`;
  },
  renameCategoryTitle: "Nombre de la categoría",
  renameCategoryAction: (name: string) => `Cambiar el nombre de ${name}`,
  archiveCategoryAction: (name: string) => `Archivar ${name}`,
  archiveCategoryTitle: (name: string) => `¿Archivar la categoría ${name}?`,
  archiveCategoryDetail: "La categoría desaparece para todos. Sus canales y mensajes se quedan.",
  joinPolicyDescription: (policy: ScopedJoinPolicy) => {
    switch (policy) {
      case "invite_only":
        return "Solo pueden unirse las personas a las que invites por su nombre.";
      case "approval":
        return "Cualquiera con el enlace para unirse puede pedirlo; tú apruebas cada solicitud.";
      case "open":
        return "Cualquiera con el enlace para unirse entra al instante.";
    }
  },
  joinLinkLabel: "Enlace para unirse",
  // Channel settings.
  granteeKinds: { everyone: "todos", role: "rol", member: "miembro" },
} as const;
