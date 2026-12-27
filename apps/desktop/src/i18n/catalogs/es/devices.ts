import { commandErrorMessage } from "../../commandErrors";
import type { DeviceSnapshot } from "../../../bridge/backend";



export const deviceMessages = {
  thisDeviceRevokedShort: "Dispositivo revocado",
  thisDeviceRevoked: "Este dispositivo fue revocado",
  thisDeviceRevokedDetail: "Este dispositivo ya no puede conectarse. Usa tus palabras de recuperación u otro dispositivo para volver a entrar.",
  setUpAgain: "Configurar este dispositivo de nuevo",
  setUpAgainTitle: "¿Configurar este dispositivo de nuevo?",
  setUpAgainDetail:
    "Este dispositivo empieza de nuevo en el emparejamiento o la restauración con tus palabras. Los datos antiguos se guardan aparte en este ordenador; no se borran.",
  setUpAgainConfirm: "Configurar de nuevo",
  title: "Dispositivos",
  backToSettings: "Volver a Ajustes",
  fieldTitle: "Mapa de dispositivos",
  archiveTitle: "Dispositivos revocados",
  connectedTitle: "Conexiones",

  connectedRefresh: "Actualizar",
  connectedLoading: "Cargando conexiones…",
  connectedUpdating: "Actualizando conexiones…",
  connectedUnavailable: "Los detalles de conexión en vivo aún no están disponibles.",
  connectedUnavailableHint: "Inténtalo de nuevo cuando la red esté lista.",
  orbitFailed: "No se pudo mostrar el mapa de dispositivos.",
  connectedReadFailed: "Falló la actualización de conexiones",
  connectedRetryHint: "Inténtalo de nuevo para leer las conexiones actuales.",
  connectedEmpty: "No estás conectado con nadie ahora mismo.",
  connectedPartial: "Puede que falten algunas conexiones en esta lectura.",
  connectedCaptured: "Última lectura",
  connectedCount: (count: number, partial: boolean) => `${partial ? "Al menos " : ""}${count} en conexión`,
  connectedServersTitle: "Servidores",
  connectedOtherTitle: "Otras conexiones",
  connectedServerMailbox: "Buzón",
  connectedServerPush: "Servidor de notificaciones",
  connectedServerMirror: (space: string) => `Espejo del Space: ${space}`,
  connectedServerMirrorGeneric: "Espejo del Space",
  connectedFriend: "Amigo",
  connectedMember: "Miembro del Space",
  connectedBot: "Bot",
  connectedPairing: "Emparejamiento",
  connectedFriendRequest: "Solicitud de amistad",
  connectedJoinRequest: "Solicitud para unirse",
  connectedUnknown: "Conexión desconocida",
  connectedDirectLan: "Directo · misma red",
  connectedDirectInternet: "Directo · internet",
  connectedRelayHost: (host: string) => `Relay · ${host}`,
  connectedSince: "Conectado desde",
  logDmReceived: "DM recibido",
  logDmSent: "DM enviado",
  logReadReceipt: "Confirmación de lectura",
  logSpaceMessage: (space: string | null) => space === null ? "Mensaje del Space" : `Mensaje del Space · ${space}`,
  logMailboxFetch: "Buzón consultado",
  connectedPath: (path: "direct" | "relayed" | "unknown") => path === "direct" ? "Directa" : path === "relayed" ? "Por retransmisión" : "Ruta desconocida",
  ledgerTitle: "Tus dispositivos",
  ledgerDescription: "Este dispositivo primero, luego tus otros dispositivos.",
  hideRemoved: "Ocultar dispositivos revocados",
  securityNotesTitle: "Notas de seguridad",
  rootSeedNote:
    "Tus palabras de recuperación controlan tu cuenta. Nunca se envían a un dispositivo que emparejas.",
  pairingNote:
    "Añade un dispositivo a tu cuenta. Puede tardar un momento en ponerse al día.",
  revocationNote:
    "Revocar cierra la sesión de un dispositivo. No puede borrar lo que ya tiene.",
  emptyTitle: "Este dispositivo no aparece",
  emptyDescription:
    "Aún no está en tu lista de dispositivos. Inténtalo de nuevo en un momento.",
  unavailableTitle: "Los dispositivos aún no están disponibles",
  unavailableDescription:
    "Tu cuenta aún no ha cargado su lista de dispositivos. Inténtalo de nuevo.",
  onlyThisDeviceTitle: "De momento, solo este dispositivo",
  onlyThisDeviceDescription:
    "Empareja otro dispositivo para usar Yappers también allí.",
  activeCount: (count: number) => `${count} con sesión iniciada`,
  pendingCount: (count: number) => `${count} sin emparejar`,
  inactiveCount: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? `${count} inactivo` : `${count} inactivos`;
  },
  conflictCount: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? `${count} necesita atención` : `${count} necesitan atención`;
  },
  revokedCount: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? `${count} revocado` : `${count} revocados`;
  },
  openDetails: (name: string) => `Abrir detalles de ${name}`,
  inspectorTitle: "Detalles del dispositivo",
  closeDetails: "Cerrar los detalles del dispositivo",
  connectionOnline: "En línea",
  connectionChecking: "Comprobando la conexión",
  connectionOffline: "Sin conexión",
  connectionUnknown: "Conexión desconocida",
  statusLabel: "Estado",
  nameLabel: "Nombre",
  platformLabel: "Plataforma",
  addedLabel: "Añadido",
  lastSeenLabel: "Visto por última vez",
  rename: "Renombrar",
  renameTitle: "Renombrar este dispositivo",
  renameDescription: "El nombre que tus otros dispositivos ven para este.",
  renameLabel: "Nombre del dispositivo",
  renameReset: "Usar el nombre del equipo",
  platform: (platform: string): string => {
    switch (platform) {
      case "windows":
        return "Windows";
      case "macos":
        return "macOS";
      case "linux":
        return "Linux";
      case "android":
        return "Android";
      case "ios":
        return "iOS";
      default:
        return platform;
    }
  },
  deviceId: "ID del dispositivo",
  keyVersion: "Versión de la clave",
  endpoint: "ID de red",
  endpointNotProjected: "No disponible",
  copyDeviceId: "Copiar ID del dispositivo",
  copyEndpointId: "Copiar ID de red",
  copyManifestId: "Copiar ID de la lista de dispositivos",
  deviceIdCopied: "ID del dispositivo copiado.",
  deviceIdCopyFailed: "No se pudo copiar el ID del dispositivo.",
  endpointIdCopied: "ID de red copiado.",
  endpointIdCopyFailed: "No se pudo copiar el ID de red.",
  manifestCopied: "ID de la lista de dispositivos copiado.",
  manifestCopyFailed: "No se pudo copiar el ID de la lista de dispositivos.",
  technicalDetails: "Detalles técnicos",
  manifestId: "ID de la lista de dispositivos",
  revokeExplanation:
    "Cierra la sesión de este dispositivo. No puede leer mensajes nuevos ni actuar en tu nombre.",
  revokeLocalNote:
    "Estás usando este dispositivo, así que no se puede revocar desde aquí.",
  revokedNote: "Se cerró la sesión de este dispositivo en tu cuenta.",
  revokeNeedsAdminNote:
    "Para quitar dispositivos, activa la administración en este dispositivo con tus palabras de recuperación.",
  revokeUnavailableNote: "Este dispositivo no se puede revocar ahora mismo.",
  removedTitle: "Dispositivo no encontrado",
  removedDescription:
    "Este dispositivo ya no está en la lista de dispositivos de tu cuenta.",
  detailHelp:
    "Muestra uno de tus dispositivos. Revocarlo lo cierra en tu cuenta.",
  comparisonTitle: "Comprueba las palabras",
  comparisonApproverStep: "El dispositivo nuevo muestra cuatro palabras. Continúa solo si son las mismas.",
  comparisonApproverAccount: "Añadiendo a",
  comparisonNoName: "Sin nombre",
  comparisonMatch: "Coinciden",
  comparisonMismatch: "No coinciden",
  comparisonApproverConfirmed: "Esperando al dispositivo nuevo…",
  comparisonWhy: "¿Por qué palabras?",
  comparisonWhyBody:
    "Que las palabras coincidan significa que tus dos dispositivos hablan entre sí, no con alguien que copió tu código. ¿No hay palabras en el otro dispositivo? Elige \"No coinciden\".",
  pairingAuthorityExplanation:
    "El dispositivo nuevo obtiene acceso completo a tu cuenta.",
  pairingEnterCode: "Introducir un código",
  showCodeStep: "En tu dispositivo nuevo, elige \"Emparejar con otro dispositivo\". Un teléfono escanea este QR; un ordenador escribe el código corto.",
  shortCodeLabel: "Código corto",
  longCodeToggle: "Mostrar el código largo",
  enterCodeInstead: "Introducir un código",
  showCodeInstead: "Mostrar un código",
  codeExpired: "Este código caducó.",
  newCode: "Código nuevo",
  keepCodePrivateBody:
    "Escanéalo solo con tu propio dispositivo. No lo muestres en un uso compartido de pantalla ni en una foto.",
  reachingNewDevice: "Conectando…",
  comparisonApproverStepReverse:
    "Toca las cuatro palabras que muestra tu dispositivo nuevo y elige \"Coinciden\".",
  comparisonWhyBodyReverse:
    "¿No hay palabras en tu dispositivo nuevo? Otra persona usó este código. Elige \"No coinciden\".",
  pairingApproved: "Dispositivo aprobado",
  pairingApprovedDetail: "El dispositivo se añadió. Puede tardar un momento en ponerse al día.",
  adminSeedExplanation:
    "Permite que este dispositivo gestione tus dispositivos. Las palabras se borran en cuanto las envíes.",
  revokeDevice: "Revocar dispositivo",
  revokeConfirmTitle: (name: string) => `¿Revocar ${name}?`,
  revokeConfirmDescription:
    "No podrá leer mensajes nuevos ni actuar en tu nombre. Conserva lo que ya tiene.",
  cleanupLabel: "Borrar también sus mensajes recientes en todas partes",
  cleanupOff: "Desactivado",
  cleanupWindow: (windowMs: number) =>
    windowMs === 3_600_000 ? "1 hora" : windowMs === 86_400_000 ? "24 horas" : "7 días",
  cleanupCounting: "Contando…",
  cleanupCount: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    if (count === 0) return "No se borrará nada";
    return rules.select(count) === "one"
      ? "Se borrará 1 mensaje"
      : `Se borrarán ${count} mensajes`;
  },
  cleanupDone: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? "1 mensaje borrado" : `${count} mensajes borrados`;
  },
  revoked: "Dispositivo revocado",
  neverConnectedNote: "Este dispositivo nunca terminó el emparejamiento.",
  removeDevice: "Quitar",
  removeConfirmTitle: (name: string) => `¿Quitar ${name}?`,
  removeConfirmDescription: "Nunca terminó el emparejamiento. Se quitará de tu cuenta.",
  removeDone: "Dispositivo quitado",
  revokeCommittedDegraded:
    "El dispositivo fue revocado, pero algunas vistas pueden tardar un momento en actualizarse.",
  pairDevice: "Emparejar dispositivo",
  localDevice: "Este dispositivo",
  otherDevice: (index: number | null) =>
    index === null ? "Otro dispositivo" : `Otro dispositivo ${index}`,
  enableAdmin: "Activar administración",
  enableAdminSubtitle: "Introduce las palabras de recuperación de tu cuenta",
  seedWords: "Palabras de recuperación",
  seedWordN: (index: number) => `Palabra de recuperación ${index}`,
  showSeedWords: "Mostrar palabras",
  pairNewDevice: "Emparejar dispositivo nuevo",

  pairingCode: "Código de emparejamiento",
  pairingCodeHint: "El código corto del dispositivo nuevo (XXXXX-XXXXX) o su código largo.",
  pairingConnecting: "Conectando…",
  pairingCodeInvalid: "Ese no es un código de emparejamiento. Copia el código completo del dispositivo nuevo.",
  pair: "Emparejar",
  status: (status: DeviceSnapshot["status"]): string => {
    switch (status) {
      case "active":
        return "Con sesión iniciada";
      case "revoked":
        return "Revocado";
      case "conflict":
        return "Necesita atención";
      case "pending":
        return "Sin emparejar";
      case "inactive":
        return "Inactivo";
    }
  },
  removal: (removal: NonNullable<DeviceSnapshot["removal"]>): string => {
    switch (removal) {
      case "removing":
        return "Quitando…";
      case "publishing":
        return "Terminando la retirada…";
      case "failed":
        return "La retirada no terminó";
    }
  },
  retryRemoval: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? "Reintentar retirada" : `Reintentar ${count} retiradas`;
  },
  removalTitle: "Retiradas de dispositivos",
  // #32/#34: the restore step (the backup search, then the devices you no longer use) and the
  // unused-device strip.
  restore: {
    fetchUnlock: "Desbloquea tu cuenta para solicitar una copia de tu respaldo.",
    unlockToFetch: "Desbloquear y pedir",
    askPending: "Tu solicitud anterior aún está en curso. Vuelve a intentarlo en un momento.",
    title: "Restaurando tu cuenta",
    connectingDevice: (name: string) => `Conectando con tu dispositivo ${name}…`,
    searching: "Buscando tu copia de seguridad",
    searchingDetail:
      "Tus amigos de confianza guardan una copia cifrada. Esto puede tardar unos minutos.",
    found: "Copia de seguridad encontrada. Restaurando…",
    needsUnlock: "Se encontró tu copia de seguridad. Desbloquea para restaurarla.",
    restore: "Restaurar",
    installed: "Amigos y Spaces restaurados",
    installedDetail: (contacts: number, spaces: number, waiting: number, failed: number) =>
      `Amigos restaurados: ${contacts}; esperando amigos: ${waiting}; sin verificar: ${failed}; Spaces restaurados: ${spaces}.`,
    continueWithoutBackup: "Omitir la copia de seguridad",
    skipTitle: "¿Empezar sin tu copia de seguridad?",
    skipDescription: "Tus amigos conservan tu copia antigua por ahora. Cuando vuelvas a hacer copia, reemplazará la suya.",
    continue: "Continuar",
    reviewTitle: "Quitar dispositivos sin usar",
    reviewLead: "Hasta que los quites, estos dispositivos aún pueden leer tus mensajes nuevos.",
    lastSeen: (ago: string) => `Visto por última vez ${ago}`,
    notSeen: "No se ha visto desde la restauración",
    removeSelected: (count: number) => `Quitar seleccionados (${count})`,
    keepAll: "Mantener todos",
    reviewDone: "Listo",
    removeTitle: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? "¿Quitar 1 dispositivo?" : `¿Quitar ${count} dispositivos?`;
    },
    removeDescription: "Dejan de recibir tus mensajes. Un dispositivo que aún tengas se puede emparejar de nuevo.",
    removed: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? "1 dispositivo quitado" : `${count} dispositivos quitados`;
    },
    removeIncomplete: "Algunos dispositivos no se quitaron. Inténtalo de nuevo desde Dispositivos.",
    removeSkipped: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one"
        ? "1 dispositivo seleccionado no se quitó porque ya no es elegible."
        : `${count} dispositivos seleccionados no se quitaron porque ya no son elegibles.`;
    },
    confirmTitle: "Se encontró tu copia de seguridad",
    settingsOverwrite: "Al completar la restauración, es posible que los ajustes de la copia sustituyan a los de este dispositivo.",
    targetChanged: "Esta copia de seguridad ya no está disponible para restaurar.",
    searchFailed: "No se pudo completar la búsqueda de la copia de seguridad.",
    confirmBody: (holder: string | null) =>
      `${holder ?? "Un amigo de confianza"} guarda una copia de seguridad tuya. ¿Restaurarla?`,
    confirmMade: "Creada",
    confirmFound: "Encontrada",
    confirmHolds: "Contiene",
    holds: (contacts: number, spaces: number) => {
      const rules = new Intl.PluralRules("es-ES");
      const friends = rules.select(contacts) === "one" ? `${contacts} amigo` : `${contacts} amigos`;
      return `${friends}, ${spaces} Spaces`;
    },
    notNow: "Ahora no",
    // RT-12: a found copy older than a backup the restore learned of.
    olderCopy: (newer: string) =>
      `Existe una copia de seguridad más reciente de esta cuenta (versión ${newer}). Esta copia es más antigua: si la instalas, vuelve un estado anterior.`,
    // RT-2: the holders that answered the restore as friends, before any friend request.
    answered: {
      title: "Estas personas respondieron como tus amigos",
      lead: "Marca a quién quieres recuperar como amigo. Solo ellos reciben una solicitud de amistad; el resto, nada.",
      send: "Enviar solicitudes de amistad",
    },
    unused: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one"
        ? "1 dispositivo no se ha visto desde hace tiempo y aún puede leer mensajes nuevos."
        : `${count} dispositivos no se han visto desde hace tiempo y aún pueden leer mensajes nuevos.`;
    },
    unusedWhere: "Quítalo en un dispositivo con tus palabras de recuperación.",
    review: "Revisar",
    stillUse: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? "Sigo usándolo" : "Sigo usándolos";
    },
    platform: { windows: "Windows", macos: "macOS", linux: "Linux", android: "Android", ios: "iOS" } as Record<string, string>,
    askFriend: "Preguntar a un amigo",
    ask: {
      title: "Restaurar desde un amigo",
      lead: "Pregunta a un amigo de confianza que guarde tu copia de seguridad: introduce su código de amigo o elígelo.",
      codeLabel: "Código de amigo",
      friendsLabel: "Tus amigos",
      send: "Preguntar",
      connecting: (name: string | null) => (name === null ? "Conectando con tu amigo…" : `Conectando con ${name}…`),
      found: (name: string | null) => (name === null ? "Se encontró tu copia de seguridad" : `${name} tiene tu copia de seguridad`),
      restoring: "Restaurando tus amigos y Spaces…",
      back: (contacts: number, spaces: number) => `Amigos recuperados: ${contacts}; Spaces recuperados: ${spaces}.`,
      reason: {
        incomplete: "Aún no se han podido restaurar algunos registros. Conservamos la copia cifrada. Vuelve a intentarlo cuando se sincronicen tus dispositivos.",
        no_copy: "Este amigo no guarda tu copia de seguridad. Prueba con otro amigo.",
        unreachable: "No se pudo contactar con este amigo. Pídele que abra Yappers e inténtalo de nuevo.",
        invalid_code: "Ese código no funcionó. Compruébalo o prueba con otro amigo.",
        needs_unlock: "Se encontró tu copia de seguridad. Desbloquea para restaurarla.",
      } as Record<string, string>,
      settingsEntry: "Recuperar mi copia de seguridad",
      // Owner request 2026-11-06: a friend's copy on a working device adds only what is missing.
      merge: {
        title: "¿Añadir lo que falta?",
        description: "Solo lo que le falta a este dispositivo viene de la copia de seguridad, y no se quita nada de aquí. Los amigos que quitaste y los Spaces que dejaste desde entonces siguen así.",
        confirm: "Añadir lo que falta",
        keptBy: "Guardada por",
        friends: "Amigos",
        spaces: "Spaces",
        settings: "Ajustes",
        nothingTitle: "No hay nada nuevo en esta copia de seguridad",
        nothingDetail: "Este dispositivo ya tiene todo lo que contiene.",
        added: (friends: number, spaces: number, settings: number) => {
          const rules = new Intl.PluralRules("es-ES");
          const parts = [
            friends > 0 ? `${friends} ${rules.select(friends) === "one" ? "amigo" : "amigos"}` : null,
            spaces > 0 ? `${spaces} ${rules.select(spaces) === "one" ? "Space" : "Spaces"}` : null,
            settings > 0 ? `${settings} ${rules.select(settings) === "one" ? "ajuste" : "ajustes"}` : null,
          ].filter((part) => part !== null);
          return parts.length === 0 ? "Copia de seguridad combinada" : `Añadido: ${parts.join(", ")}`;
        },
      },
      summary: {
        searching: "Seguimos buscando con tus amigos",
        restoring: "Restaurando…",
        waiting: "Encontrada, esperándote",
        restored: "Restaurada",
        not_found: "Aún no encontrada",
      },
    },
  },
  orbitLabel: "Órbita de conexiones: este dispositivo en el centro, cada conexión en su propia órbita",
  orbitRelayVia: (host: string) => `Relay · ${host}`,
  orbitDirect: "Directa",
  orbitOffline: "Sin conexión",
  orbitRtt: (ms: number) => `${ms < 1 ? "<1" : ms} ms`,
  orbitGate: (host: string) => `Servidor relay · ${host}`,
  networkThisDevice: "Este dispositivo",
  networkDevice: "Dispositivo",
  networkHomeRelay: "Relay principal",
  networkPrivacy: "Modo privado",
  networkPrivacyState: (on: boolean) => on ? "Activado" : "Desactivado",
  networkLinks: "Conexiones",
  networkLinksValue: (direct: number, relayed: number) => `${direct} directas · ${relayed} por relay`,
  activityTitle: "Actividad",
  mapInfoLabel: "Acerca del mapa de dispositivos",
  hudYou: "Tú",
  hudAbstract: "Lugares abstractos · sin IP",
  legendDirect: "Directa",
  legendRelay: "Por un relay",
  logTyping: "escribiendo",
  error: (code: string): string => commandErrorMessage("en", code, "devices.error"),
} as const;
