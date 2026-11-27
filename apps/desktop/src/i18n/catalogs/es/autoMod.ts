// Reglas de AutoMod de un Space (2026-11-27): filtro de enlaces, límite de menciones y umbrales de
// spam junto al filtro de palabras. La app de cada miembro aplica la misma regla firmada; una app
// modificada aún puede leer lo retenido.

export const autoModMessages = {
  section: {
    title: "AutoMod",
    lead: "Retén o bloquea enlaces, menciones masivas y spam.",
    honesty: "AutoMod se ejecuta en el dispositivo de cada miembro. Una app modificada aún puede leer lo retenido.",
    loading: "Cargando AutoMod",
    loadFailedTitle: "No se pudo cargar AutoMod",
    noPermission: "Cambiar AutoMod necesita el permiso Moderar mensajes.",

    linkTitle: "Enlaces",
    linkLead: "Elige qué enlaces puede llevar un mensaje.",
    linkModeLabel: "Regla de enlaces",
    modes: {
      off: "Desactivada",
      blockAll: "Bloquear todos los enlaces",
      allow: "Permitir solo los dominios listados",
      block: "Bloquear los dominios listados",
    },
    linkActionLabel: "Cuando un enlace rompe la regla",
    actions: {
      hold: "Retener para revisión",
      block: "Bloquear",
    },
    domainsLabel: "Dominios permitidos o bloqueados",
    domainsHint: "example.com también cubre sus subdominios. Como máximo 200.",
    domainsPlaceholder: "example.com",
    addDomain: "Añadir dominio",
    removeDomain: (domain: string): string => `Quitar ${domain}`,
    noDomains: "No hay dominios listados.",
    domainProblem: "Escribe un dominio, no un enlace con ruta.",
    linkExemptRoleLabel: "Exención de enlaces",
    linkExemptRoleHint: "Los miembros de este rol pueden publicar enlaces libremente.",
    noRole: "Sin rol",

    mentionTitle: "Menciones",
    mentionLead: "Limita cuántas personas o roles nombra un mensaje.",
    mentionLimitLabel: "Máximo de menciones",
    mentionLimitHint: "0 desactiva la regla. Pasarse necesita Moderar mensajes.",
    mentionLimitUnit: "menciones",

    repeatTitle: "Texto repetido",
    repeatLead: "Retén el mismo texto publicado una y otra vez.",
    repeatCountLabel: "Copias",
    repeatCountHint: "La tercera copia y las siguientes esperan revisión.",
    repeatWindowLabel: "Dentro de",
    repeatWindowUnit: "segundos",

    rateTitle: "Ritmo de mensajes",
    rateLead: "Retén los mensajes de un miembro por encima del ritmo.",
    rateCountLabel: "Mensajes por 10 segundos",
    rateCountHint: "Los mensajes por encima esperan revisión.",

    exemptTitle: "Exenciones",
    exemptLead: "El propietario y los Admins siempre están exentos. Añade roles aquí.",
    exemptRolesLabel: "Roles exentos",
    exemptRolesHint: "Hasta ocho roles.",
    noExemptRoles: "Sin roles extra.",

    save: "Guardar AutoMod",
    revert: "Deshacer cambios",
    saved: "AutoMod guardado.",
    nothingChanged: "Nada cambió.",
    saveFailed: "No se pudo guardar AutoMod.",
    changedElsewhereTitle: "AutoMod cambió en otro lugar",
    changedElsewhere: "Otro moderador guardó cambios. Recarga para verlos; los tuyos se perderán.",
    reload: "Recargar",
    limits: (domains: number, max: number, roles: number, maxRoles: number): string =>
      `${domains} de ${max} dominios. ${roles} de ${maxRoles} roles exentos.`,
  },
} as const;
