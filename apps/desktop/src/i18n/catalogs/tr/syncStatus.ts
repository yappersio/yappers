import type { MessageCatalog } from "../../types";

/** Turkish mirror of ../../en/syncStatus.ts. */
export const syncStatusMessages: MessageCatalog["syncStatus"] = {
  label: "Eşitleme durumu",
  title: "Eşitleme durumu",
  catchingUpTitle: "Eşitleniyor",
  unavailable: "Durum kullanılamıyor.",
  retry: "Tekrar dene",
  connection: {
    onlineDirect: "Çevrimiçi, doğrudan",
    onlineServers: "Çevrimiçi, Yappers sunucuları üzerinden",
    offline: "Çevrimdışı, yeniden deneniyor",
  },
  devices: {
    upToDate: (formatted: string) => `${formatted} cihaz güncel`,
    syncingWith: (name: string) => `${name} ile eşitleniyor`,
  },
  spaces: {
    upToDate: (formatted: string) => `${formatted} Space güncel`,
    catchingUp: (formatted: string) => `${formatted} Space eşitleniyor`,
    records: (formatted: string) => `${formatted} kayıt alınacak`,
  },
  messages: {
    waiting: (formatted: string) => `${formatted} mesaj gönderilmeyi bekliyor`,
    noneWaiting: "Gönderilmeyi bekleyen mesaj yok",
    checked: (ago: string) => `kontrol edildi ${ago}`,
    checkedNow: "az önce kontrol edildi",
  },
  files: {
    summary: (uploads: string, downloads: string, percent: string) =>
      `${uploads} yükleniyor, ${downloads} indiriliyor · ${percent}`,
    summaryPlain: (uploads: string, downloads: string) =>
      `${uploads} yükleniyor, ${downloads} indiriliyor`,
    uploading: (formatted: string, percent: string) => `${formatted} yükleniyor · ${percent}`,
    uploadingPlain: (formatted: string) => `${formatted} yükleniyor`,
    downloading: (formatted: string, percent: string) => `${formatted} indiriliyor · ${percent}`,
    downloadingPlain: (formatted: string) => `${formatted} indiriliyor`,
    percent: (formatted: string) => `%${formatted}`,
    progressLabel: "Dosya aktarımları",
    openDownloads: "İndirilenleri aç",
  },
  backup: {
    lastBackup: (ago: string) => `Son yedekleme ${ago}`,
    lastBackupNow: "Son yedekleme az önce",
    never: "Henüz yedeklenmedi",
    holding: (formatted: string) => `${formatted} arkadaşın yedeği tutuluyor`,
  },
  call: {
    inCall: (formatted: string) => `Aramada: ${formatted} kişi`,
  },
};
