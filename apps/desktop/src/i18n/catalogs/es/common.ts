export const commonMessages = {
  appName: "Yappers",
  close: "Cerrar",
  back: "Atrás",
  details: "Detalles",
  save: "Guardar",
  cancel: "Cancelar",
  retry: "Reintentar",
  loading: "Cargando",
  clear: "Limpiar",
  notifications: "Notificaciones",
  toastCount: (count: number) => `\u00d7${count}`,
  resizePanel: "Redimensionar panel",
  unknownPeer: "Persona desconocida",
  keys: {
    ctrl: "Ctrl",
  },
  textEditing: {
    menuLabel: "Acciones de edición de texto",
    undo: "Deshacer",
    cut: "Cortar",
    copy: "Copiar",
    paste: "Pegar",
    pasteFailed: "No se pudo pegar. Pulsa Ctrl+V en su lugar.",
    selectAll: "Seleccionar todo",
  },
  dialog: {
    discardTitle: "¿Descartar los cambios?",
    discardDescription: "Tus cambios no están guardados.",
    discard: "Descartar cambios",
    keepEditing: "Seguir editando",
  },
  confirm: {
    invalidated: "Ese elemento ya no existe.",
  },
  windowMenu: {
    label: "Ventana",
    restore: "Restaurar",
    minimize: "Minimizar",
    maximize: "Maximizar",
    close: "Cerrar",
  },
  generation: (value: number) => `Generación ${value}`,
  infoTips: {
    relay: {
      label: "¿Qué es un servidor de retransmisión?",
      text: "Cuando tu dispositivo no puede llegar a alguien directamente, un servidor de retransmisión pasa el tráfico cifrado. No puede leer nada. Cualquiera puede tener su propio servidor de retransmisión independiente.",
    },
    spaceRelays: {
      label: "¿Qué son los servidores de retransmisión del Space?",
      text: "Servidores de retransmisión que este Space propone a sus miembros. Tus propios ajustes de conexión siempre van primero.",
    },
    mailbox: {
      label: "¿Qué es el buzón?",
      text: "Guarda tus mensajes cifrados mientras Yappers está cerrado y te los entrega cuando vuelves. No puede leerlos. Cualquiera puede tener y usar su propio servidor de buzón.",
    },
    contribution: {
      label: "¿Qué son las copias?",
      text: "Tu dispositivo guarda copias cifradas de los archivos de Space que abres y las pasa a otros miembros, para que los archivos sigan abriéndose cuando quien los envió está desconectado. Los archivos de mensajes directos nunca se pasan.",
    },
    privateMode: {
      label: "¿Qué es el modo privado?",
      text: "El modo privado envía todo por servidores de retransmisión, así nadie ve tu dirección IP. Las llamadas y el uso compartido de pantalla pueden perder calidad. Cualquiera puede tener su propio servidor de retransmisión independiente.",
    },
    trustedFriend: {
      label: "¿Qué es un amigo de confianza?",
      text: "Si pierdes el acceso a tus dispositivos, puedes recuperar las copias de seguridad que guarda tu amigo después de iniciar sesión con tus palabras de recuperación. Las copias se actualizan con regularidad.",
    },
    trustedPending: {
      label: "¿Qué está esperando?",
      text: (name: string) =>
        `Cuando ${name} también te haga amigo de confianza, podrás descargar tus datos de tus amigos si pierdes el acceso a tus dispositivos.`,
    },
    mirror: {
      label: "¿Qué es un espejo?",
      text: "Un dispositivo espejo guarda los mensajes y archivos del Space y los sirve a los miembros, para que el Space siga disponible cuando otros están desconectados.",
    },
    spaceWaker: {
      label: "¿Qué hace despertar a los miembros dormidos?",
      text: "Este dispositivo vigila la actividad nueva del Space y pide a cada miembro dormido un aviso sin contenido a su propio buzón. Sus teléfonos reciben y muestran el aviso por su cuenta. Solo pueden hacerlo el propietario de un Space, un administrador o un espejo.",
    },
    cache: {
      label: "¿Qué es la caché?",
      text: "Los archivos de otras personas que abriste en Spaces, guardados en este dispositivo para que se abran al instante la próxima vez. Los archivos de tus chats se guardan aparte.",
    },
    devicePairing: {
      label: "¿Qué es el emparejamiento de dispositivos?",
      text: "El emparejamiento añade otro teléfono u ordenador a tu cuenta. Tus chats y Spaces vienen con él, y puedes quitarlo cuando quieras.",
    },
    accountId: {
      label: "¿Qué es el ID de cuenta?",
      text: "El ID permanente de tu cuenta. Compártelo para añadir amigos, configurar tus propios servidores o pedir ayuda. Nunca cambia.",
    },
    theme: {
      label: "¿Qué es un tema?",
      text: "Un archivo de tema cambia los colores de un diseño integrado. Puede cambiar colores y algunas decisiones de estructura, nunca el diseño, el comportamiento ni las superficies de seguridad de la app.",
    },
  },
  units: {
    byte: "B",
    kibibyte: "KB",
    mebibyte: "MB",
    gibibyte: "GB",
    tebibyte: "TB",
    mebibytesPerSecond: "MiB/s",
    day: "días",
  },
  fileFilters: {
    zip: "Archivo ZIP",
    text: "Texto",
    backup: "Copia de seguridad de Yappers",
  },
} as const;
