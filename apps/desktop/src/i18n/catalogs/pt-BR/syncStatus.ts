/**
 * The logo's sync status: what is syncing now, in counts, device names and
 * times only. A row appears only when it applies.
 */
export const syncStatusMessages = {
  label: "Status de sincronização",
  title: "Status de sincronização",
  catchingUpTitle: "Atualizando",
  unavailable: "Status indisponível.",
  retry: "Tentar de novo",
  connection: {
    onlineDirect: "On-line, direto",
    onlineServers: "On-line, pelos servidores do Yappers",
    offline: "Off-line, tentando de novo",
  },
  devices: {
    upToDate: (formatted: string) => {
      const count = Number(formatted.replace(/\D/g, ""));
      const plural = new Intl.PluralRules("pt-BR");
      return `Em dia em ${formatted} ${plural.select(count) === "one" ? "dispositivo" : "dispositivos"}`;
    },
    syncingWith: (name: string) => `Sincronizando com ${name}`,
  },
  spaces: {
    upToDate: (formatted: string) => {
      const count = Number(formatted.replace(/\D/g, ""));
      const plural = new Intl.PluralRules("pt-BR");
      return `${formatted} ${plural.select(count) === "one" ? "Space" : "Spaces"} em dia`;
    },
    catchingUp: (formatted: string) => {
      const count = Number(formatted.replace(/\D/g, ""));
      const plural = new Intl.PluralRules("pt-BR");
      return `Atualizando ${formatted} ${plural.select(count) === "one" ? "Space" : "Spaces"}`;
    },
    records: (formatted: string) => {
      const count = Number(formatted.replace(/\D/g, ""));
      const plural = new Intl.PluralRules("pt-BR");
      return `${formatted} ${plural.select(count) === "one" ? "registro a buscar" : "registros a buscar"}`;
    },
  },
  messages: {
    waiting: (formatted: string) => {
      const count = Number(formatted.replace(/\D/g, ""));
      const plural = new Intl.PluralRules("pt-BR");
      return `${formatted} ${plural.select(count) === "one" ? "mensagem aguardando envio" : "mensagens aguardando envio"}`;
    },
    noneWaiting: "Nenhuma mensagem aguardando envio",
    checked: (ago: string) => `verificado ${ago}`,
    checkedNow: "verificado agora",
  },
  files: {
    summary: (uploads: string, downloads: string, percent: string) =>
      `${uploads} em envio, ${downloads} em download · ${percent}`,
    summaryPlain: (uploads: string, downloads: string) =>
      `${uploads} em envio, ${downloads} em download`,
    uploading: (formatted: string, percent: string) => `${formatted} em envio · ${percent}`,
    uploadingPlain: (formatted: string) => `${formatted} em envio`,
    downloading: (formatted: string, percent: string) => `${formatted} em download · ${percent}`,
    downloadingPlain: (formatted: string) => `${formatted} em download`,
    percent: (formatted: string) => `${formatted}%`,
    progressLabel: "Transferências de arquivos",
    openDownloads: "Abrir Downloads",
  },
  backup: {
    lastBackup: (ago: string) => `Último backup ${ago}`,
    lastBackupNow: "Último backup agora mesmo",
    never: "Nenhum backup ainda",
    holding: (formatted: string) => {
      const count = Number(formatted.replace(/\D/g, ""));
      const plural = new Intl.PluralRules("pt-BR");
      return `Guardando backups de ${formatted} ${plural.select(count) === "one" ? "amigo" : "amigos"}`;
    },
  },
  call: {
    inCall: (formatted: string) => {
      const count = Number(formatted.replace(/\D/g, ""));
      const plural = new Intl.PluralRules("pt-BR");
      return `Em chamada: ${formatted} ${plural.select(count) === "one" ? "pessoa" : "pessoas"}`;
    },
  },
} as const;
