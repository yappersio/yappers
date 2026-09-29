// Turkish catalog mirror of ../en/experienceHorizon.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const experienceHorizonMessages: MessageCatalog["experienceHorizon"] = {
  encryption: {
    short: "E2EE",
    full: "Uçtan uca şifreli",
  },
  header: {
    refreshing: "Yenileniyor",
    failed: "Yenilenemedi",
  },
  peek: {
    channels: (count: number) => `${count} kanal`,
    unread: (count: number) => `${count} okunmamış`,
    voiceHere: "Burada sestesin",
    owner: "Bu Space'in sahibisin",
    here: "Buradasın",
    travel: "Gitmek için tıkla",
  },
  network: {
    voice: (count: number) => `${count} eşle sesli`,
    direct: (count: number) => `${count} doğrudan`,
    relayed: (count: number) => `${count} aktarıcı üzerinden`,
    connecting: (count: number) => `${count} bağlanıyor`,
    online: "Çevrimiçi",
    starting: "Bağlanıyor",
    offline: "Çevrimdışı",
    error: "Ağ hatası",
    notConfigured: "Kurulmadı",
    devices: (count: number) => `${count} cihaz`,
    thisDevice: "Yalnızca bu cihaz",
    mailboxReady: "Posta kutusuna ulaşılıyor",
    mailboxDown: "Posta kutusuna ulaşılamıyor",
    storage: "Depolama ilgi bekliyor",
  },
  linkMap: {
    you: "Sen",
    more: (count: number) => `+${count} daha`,
    pathDirect: "doğrudan",
    pathRelayed: "aktarıcı üzerinden",
    pathConnecting: "bağlanıyor",
    pathOnline: "çevrimiçi, canlı bağlantı yok",
    yourDevice: "senin cihazın",
  },
  portal: {
    members: (count: number) => `${count} üye`,
    channels: (count: number) => `${count} kanal`,
  },
  home: {
    artworks: { tokyo: "Tokyo", istanbul: "İstanbul" },
    coordinates: (latitude: string, longitude: string) => `${latitude}° K ${longitude}° D`,
  },
};
