// Accounts on this device (#156): the switcher in the identity strip, the
// switch status, Settings › Accounts, its rename and remove copy, and the
// routed-wake and startup words the later screens use.

export const accountsMessages = {
  menu: {
    switch: "Cambiar de cuenta",
    add: "Añadir cuenta",
    manage: "Gestionar cuentas",
  },
  status: {
    switching: (label: string): string => `Cambiando a ${label}…`,
    preparing: "Preparando la cuenta…",
    busy: "Esa cuenta aún se está cerrando. Inténtalo de nuevo en un momento.",
  },
  tip: {
    oneOnline:
      "Solo hay una cuenta en línea a la vez. Las demás reciben mensajes y se ponen al día cuando vuelves a ellas.",
    wait: "Los mensajes esperan hasta 30 días para una cuenta que no estás usando.",
  },
  confirm: {
    call: {
      title: "¿Cambiar y salir de la llamada?",
      body: "Tu llamada, canal de voz o uso compartido de pantalla termina primero.",
      ok: "Cambiar",
      cancel: "Quedarme",
    },
    setup: {
      title: "¿Cambiar mientras se está configurando?",
      body: "La configuración se detiene y continúa cuando vuelves a esta cuenta.",
    },
  },
  rename: {
    label: "Nombre en este dispositivo",
    tip: "Solo tú ves este nombre.",
    toast: "Nombre guardado",
  },
  row: {
    lastUsed: (time: string): string => `Último uso: ${time}`,
    attention: "Necesita atención",
    setup: "Aún sin configurar",
    unnamed: "Cuenta sin nombre",
    pushWaiting: "Actividad nueva",
  },
  remove: {
    title: (label: string): string => `¿Quitar ${label} de este dispositivo?`,
    body:
      "Se borran sus mensajes y claves en este dispositivo. Para volver, necesitas tus palabras de recuperación u otro dispositivo.",
    ok: "Quitar",
    inactive: "Cambia a esta cuenta para quitarla.",
    offline: "No se pudieron desactivar sus notificaciones. ¿Quitarla igualmente?",
    toast: "Cuenta quitada",
    oldData: {
      title: (label: string): string => `¿Borrar también los datos antiguos guardados aparte de ${label}?`,
      body:
        "Empezar de cero guardó aparte en este ordenador los datos anteriores de esta cuenta. Quitar la cuenta también borra esos datos antiguos y sus claves, y Recuperar datos ya no podrá leerlos.",
      ok: "Borrar también los datos antiguos",
    },
  },
  section: "Cuentas",
  whileInactive: {
    label: "Mientras no está en uso",
    off: "Desactivado",
    offHint: "Solo le llegan notificaciones push.",
    light: "Avisos",
    lightHint: "Los mensajes y llamadas llegan y te avisan.",
    seeder: "Avisos y compartir",
    seederHint:
      "También mantiene sus Spaces y archivos disponibles para los demás. Usa algo de ancho de banda y se pausa con batería o en redes de datos. Aparece en línea si compartes tu estado.",
    lockedHint: "Las cuentas con contraseña de la app solo reciben notificaciones push.",
    unavailableHint: "Por ahora solo le llegan notificaciones push.",
    linkHint: "Quien esté en tus Spaces puede ver que estas cuentas están en el mismo dispositivo.",
  },
  startup: {
    other: "Usar otra cuenta",
    remove: "Quitar esta cuenta de este dispositivo",
  },
  onboarding: {
    back: (label: string): string => `Volver a ${label}`,
  },
  picker: {
    title: "Elige una cuenta",
    lead: "Elige la cuenta que quieres abrir. Aun así recibirás notificaciones de mensajes de las demás.",
    add: "Añadir cuenta",
    start: "Empezar",
    autoOpen: "Abrir al inicio",
    autoOpenFor: (label: string): string => `Abrir ${label} al inicio`,
    autoOpenHint: "Abre esta cuenta en cuanto arranca Yappers.",
    empty: "Aún no hay cuentas en este dispositivo.",
    unread: (count: number): string => `${count} sin leer`,
    open: (label: string): string => `Abrir ${label}`,
  },
  duplicate: "Esta cuenta ya está en este dispositivo.",
  notice: {
    activity: (label: string): string => `Actividad nueva · ${label}`,
    call: (label: string): string => `Llamada en ${label}`,
    other: "Puede que otra cuenta tenga mensajes nuevos",
  },
  deadhandShortcut: "Funciona mientras esta cuenta sea la que está en uso.",
} as const;
