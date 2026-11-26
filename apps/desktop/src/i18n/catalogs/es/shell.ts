import { commandErrorMessage } from "../../commandErrors";
// Catalog of the shell core (design-system 9): title strip, window controls
// and menu, system navigation, switcher, identity strip, status pill and
// shortcuts. Owned by P2A.

export const shellMessages = {
  /** Route names: the system navigation, the nav column's name and a portal's origin label. */
  routes: {
    workspaces: "Canvas",
    home: "Inicio",
    people: "Personas",
    messages: "Mensajes",
    spaces: "Spaces",
    devices: "Dispositivos",
    activity: "Actividad",
    settings: "Ajustes",
  },
  regions: {
    banner: "Yappers",
    sysnav: "Yappers",
    switcher: "Spaces",
  },
  sysnav: {
    more: "Más",
    peopleAttention: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one"
        ? `Personas, ${count} solicitud pendiente`
        : `Personas, ${count} solicitudes pendientes`;
    },
    messagesUnread: (count: number) => `Mensajes, ${count} sin leer`,
    settings: "Ajustes",
  },
  search: {
    label: "Buscar",
  },
  status: {
    online: "En línea",
    starting: "Iniciando\u2026",
    waiting: "Sin cuenta",
    offline: "Sin conexión",
    networkError: "Error de red",
    notConfigured: "Sin configurar",
    refreshing: "Actualizando",
    storageLimited: "Almacenamiento limitado",
    storageLimitedDetail:
      "El almacenamiento necesita atención; lo que hay aquí sigue siendo legible.",
    refreshFailed: "No se pudo actualizar el estado.",
    openActivity: (state: string) => `${state}. Abrir la actividad de red`,
    node: (id: string) => `Nodo ${id}`,
    jumping: (from: string, to: string) => `Saltando de ${from} a ${to}`,
    jumpingSpoken: (from: string, to: string) => `Saltando de ${from} a ${to}`,
    paths: (direct: number, relayed: number) => `Directas: ${direct} \u00b7 por retransmisión: ${relayed}`,
  },
  window: {
    menu: "Ventana",
    minimize: "Minimizar",
    maximize: "Maximizar",
    restore: "Restaurar",
    close: "Cerrar",
  },
  drawer: {
    open: "Abrir navegación",
    close: "Cerrar navegación",
  },
  switcher: {
    error: "No se pudieron cargar los Spaces.",
    retry: "Reintentar",
    create: "Space nuevo",
    join: "Unirse con un código o enlace",
    addSpace: "Añadir un Space",
    addSpaceCreateDescription: "Crea tu propio Space",
    addSpaceJoin: "Unirse a un Space",
    addSpaceJoinDescription: "Enlace o código de invitación",
    unread: (count: number) => `${count} sin leer`,
    voiceLive: "voz conectada",
    refreshing: "actualizando",
    owner: "propietario",
    syncingSpace: "Sincronizando Space",
    syncing: {
      connecting: "sincronizando",
      noPeerReachable: "esperando a un miembro en línea",
      unreachable: "no se pudo sincronizar",
    },
    spaceItem: (name: string, facts: readonly string[]) =>
      facts.length === 0 ? name : `${name}, ${facts.join(", ")}`,
    groupItem: (name: string, count: number) => `${name}, grupo de ${count}`,
    itemMenu: (name: string) => `Acciones para ${name}`,
    pin: "Fijar",
    unpin: "Dejar de fijar",
    moveEarlier: "Mover antes",
    moveLater: "Mover después",
    moveToGroup: "Mover al grupo",
    newGroup: "Grupo nuevo",
    removeFromGroup: "Quitar del grupo",
    renameGroup: "Cambiar nombre del grupo",
    leaveSpace: "Salir del Space",
    leaveFailed: (_code: string) => commandErrorMessage("en", _code, "shell.leaveFailed"),
    layoutFailed: "El orden del selector no se pudo guardar en este dispositivo.",
  },
  peek: {
    channels: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${count} canal` : `${count} canales`;
    },
    unread: (count: number) => `${count} sin leer`,
    voiceHere: "Estás en voz aquí",
    owner: "Este Space es tuyo",
  },
  spaceHeader: {
    members: (count: number, formatted: string) => {
      const rules = new Intl.PluralRules("es-ES");
      return `${formatted} ${rules.select(count) === "one" ? "miembro" : "miembros"}`;
    },
    online: (formatted: string) => `${formatted} en línea`,
    syncing: {
      connecting: "Sincronizando",
      noPeerReachable: "Esperando a un miembro en línea",
      unreachable: "No se pudo sincronizar",
    },
    retry: "Reintentar",
  },
  /** 0.0.1 test #75: a Space this device is still fetching -- its status dialog, menu and actions. */
  syncingSpace: {
    state: {
      connecting: "Sincronizando…",
      noPeerReachable: "Esperando a un miembro en línea",
      unreachable: "No se pudo sincronizar",
    },
    step: {
      connecting: "Recibiendo este Space de un miembro.",
      noPeerReachable: "Esperando a un miembro en línea",
      unreachable: "No se pudo sincronizar",
    },
    lastTried: (ago: string) => `Último intento ${ago}`,
    lastTriedNow: "Último intento ahora mismo",
    notTried: "Aún sin intentar",
    members: (count: number, formatted: string) => {
      const rules = new Intl.PluralRules("es-ES");
      return count === 0
        ? "Aún no se conoce ningún miembro"
        : rules.select(count) === "one"
          ? `${formatted} miembro puede compartirlo`
          : `${formatted} miembros pueden compartirlo`;
    },
    status: "Estado de sincronización",
    retry: "Reintentar",
    retrying: "Reintentando",
    retryFailed: (code: string) => commandErrorMessage("en", code),
    leaveTitle: (name: string) => `¿Salir de ${name}?`,
    leaveDetail: "Sale de tus Spaces en todos tus dispositivos. Una invitación te trae de vuelta.",
    left: "Has salido del Space",
    leaveFailed: (code: string) => commandErrorMessage("en", code, "shell.leaveFailed"),
  },
  /** The link maps of Open Sky, Aperture and the default: how each node is reached, for the list read aloud. */
  linkMap: {
    pathDirect: "directa",
    pathRelayed: "por retransmisión",
    pathConnecting: "conectando",
    pathOnline: "en línea, sin enlace activo",
    yourDevice: "tu dispositivo",
  },
  identity: {
    label: "Tu cuenta",
    thisDevice: "Este dispositivo",
    noProfile: "Configura tu perfil",
    online: "En línea",
    offline: "Sin conexión",
    appearOffline: "Aparecer sin conexión",
    deviceOnly: "Solo este dispositivo",
    statusUnknown: "Estado no disponible",
    changeStatus: (status: string) => `${status}. Cambiar estado`,
    retryStatus: "Reintentar estado",
    mute: "Silenciar",
    deafen: "Ensordecer",
    settings: "Ajustes",
    loadingFriendCode: "Cargando el código de amigo\u2026",
    gettingFriendCode: "Obteniendo el código de amigo\u2026",
    getFriendCode: "Obtener un código de amigo",
    retryFriendCode: "Reintentar el código de amigo",
    copyFriendCode: (code: string) => `Copiar el código de amigo ${code}`,
    copyingFriendCode: "Copiando el código de amigo\u2026",
    friendCodeHidden: "Código de amigo oculto mientras compartes",
    friendCodeCopied: "Código de amigo copiado",
    friendCodeCopyFailed: "No se pudo copiar el código de amigo.",
    friendCodeGetFailed: "No se pudo crear el código de amigo. Inténtalo de nuevo.",
  },
  voiceChip: {
    open: (place: string) => `Voz: ${place}. Abrir el panel de voz`,
    mute: "Silenciar",
    unmute: "Activar micrófono",
    leave: "Desconectar",
  },
  context: {
    show: "Mostrar detalles",
    hide: "Ocultar detalles",
    resize: "Redimensionar detalles",
    close: "Cerrar detalles",
    fallback: "Detalles",
  },
  shortcuts: {
    title: "Atajos de teclado",
    description: "Las mismas teclas funcionan en todas las experiencias.",
    groups: {
      navigation: "Navegación",
      messages: "Mensajes",
      voice: "Voz",
      general: "General",
    },
    items: {
      palette: "Abrir la paleta de comandos",
      search: "Buscar en el lugar actual",
      previousSpace: "Space anterior",
      nextSpace: "Space siguiente",
      spaceByNumber: "Space 1 a 9 en el orden del selector",
      previousChannel: "Canal anterior",
      nextChannel: "Canal siguiente",
      previousUnread: "Canal anterior con mensajes sin leer",
      nextUnread: "Canal siguiente con mensajes sin leer",
      nextRegion: "Región siguiente",
      previousRegion: "Región anterior",
      newestToast: "Notificación más reciente",
      settings: "Ajustes",
      lock: "Bloquear Yappers",
      shortcuts: "Atajos de teclado",
      windowMenu: "Menú de ventana",
      contextMenu: "Menú del elemento enfocado",
      closeLayer: "Cerrar, cancelar o limpiar",
      editLast: "Editar tu último mensaje, con el editor vacío",
      sharedContent: "Medios, archivos y enlaces compartidos de esta conversación",
      mute: "Silenciar",
      deafen: "Ensordecer",
      pushToTalk: "Pulsar para hablar, mientras se mantiene",
    },
    range: (from: string, to: string) => `${from} a ${to}`,
  },
  keys: {
    ctrl: "Ctrl",
    alt: "Alt",
    shift: "Mayús",
    names: {
      ArrowUp: "Arriba",
      ArrowDown: "Abajo",
      ArrowLeft: "Izquierda",
      ArrowRight: "Derecha",
      Escape: "Esc",
      " ": "Espacio",
      k: "K",
      f: "F",
      l: "L",
      m: "M",
      d: "D",
      "`": "Acento grave",
    },
  },
  notFound: {
    title: "Destino no disponible",
    detail:
      "Puede que se haya quitado o que no sea compatible aquí.",
    home: "Volver al inicio",
  },
  routeError: {
    title: "No se pudo abrir esta vista",
    detail: "Algo salió mal. Tus datos no han cambiado.",
    reload: "Recargar esta vista",
  },
} as const;
