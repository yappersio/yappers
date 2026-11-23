/**
 * The logo's sync status: what is syncing now, in counts, device names and
 * times only. A row appears only when it applies.
 */
export const syncStatusMessages = {
  label: "Estado de sincronización",
  title: "Estado de sincronización",
  catchingUpTitle: "Poniéndose al día",
  unavailable: "Estado no disponible.",
  retry: "Reintentar",
  connection: {
    onlineDirect: "En línea, directa",
    onlineServers: "En línea, a través de los servidores de Yappers",
    offline: "Sin conexión, reintentando",
  },
  devices: {
    upToDate: (formatted: string) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(Number(formatted)) === "one"
        ? `Al día en ${formatted} dispositivo`
        : `Al día en ${formatted} dispositivos`;
    },
    syncingWith: (name: string) => `Sincronizando con ${name}`,
  },
  spaces: {
    upToDate: (formatted: string) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(Number(formatted)) === "one"
        ? `${formatted} Space al día`
        : `${formatted} Spaces al día`;
    },
    catchingUp: (formatted: string) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(Number(formatted)) === "one"
        ? `Poniendo al día ${formatted} Space`
        : `Poniendo al día ${formatted} Spaces`;
    },
    records: (formatted: string) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(Number(formatted)) === "one"
        ? `Queda ${formatted} registro por recibir`
        : `Quedan ${formatted} registros por recibir`;
    },
  },
  messages: {
    waiting: (formatted: string) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(Number(formatted)) === "one"
        ? `${formatted} mensaje esperando para enviarse`
        : `${formatted} mensajes esperando para enviarse`;
    },
    noneWaiting: "No hay mensajes esperando para enviarse",
    checked: (ago: string) => `comprobado ${ago}`,
    checkedNow: "comprobado ahora mismo",
  },
  files: {
    summary: (uploads: string, downloads: string, percent: string) =>
      `${uploads} subiendo, ${downloads} descargando · ${percent}`,
    summaryPlain: (uploads: string, downloads: string) =>
      `${uploads} subiendo, ${downloads} descargando`,
    uploading: (formatted: string, percent: string) => `${formatted} subiendo · ${percent}`,
    uploadingPlain: (formatted: string) => `${formatted} subiendo`,
    downloading: (formatted: string, percent: string) => `${formatted} descargando · ${percent}`,
    downloadingPlain: (formatted: string) => `${formatted} descargando`,
    percent: (formatted: string) => `${formatted}%`,
    progressLabel: "Transferencias de archivos",
    openDownloads: "Abrir Descargas",
  },
  backup: {
    lastBackup: (ago: string) => `Última copia ${ago}`,
    lastBackupNow: "Última copia hace un momento",
    never: "Aún sin copia de seguridad",
    holding: (formatted: string) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(Number(formatted)) === "one"
        ? `Guardando copias de ${formatted} amigo`
        : `Guardando copias de ${formatted} amigos`;
    },
  },
  call: {
    inCall: (formatted: string) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(Number(formatted)) === "one"
        ? `En una llamada: ${formatted} persona`
        : `En una llamada: ${formatted} personas`;
    },
  },
} as const;
