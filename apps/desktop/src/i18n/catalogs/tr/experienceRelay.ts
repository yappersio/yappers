// Turkish catalog mirror of ../en/experienceRelay.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const experienceRelayMessages: MessageCatalog["experienceRelay"] = {
  encryption: {
    short: "E2EE",
    full: "Uçtan uca şifreli",
  },
  doors: {
    head: "Space'ler",
    tag: "İnsanlar [doğrudan] bağlanır",
    create: "Yeni Space",
    join: "Katıl",
    build: (version: string) => `Build ${version}`,
  },
  place: {
    node: (index: string) => `Düğüm ${index}`,
    refreshing: "Yenileniyor",
    refreshFailed: "Yenilenemedi",
  },
  peek: {
    channels: (count: number) => `${count} kanal`,
    unread: (count: number) => `${count} okunmamış`,
    voice: "Burada ses açık",
    owner: "Sahibi",
  },
  channelStart: {
    kicker: "Kanalın başı",
    welcome: "#{name} kanalına hoş geldin",
    history: "Geçmiş üyelerin cihazlarında",
  },
  linkMap: {
    title: "Bağlantı haritası",
    status: {
      live: (links: number) => `Canlı ${links}`,
      connecting: "Bağlanıyor",
      idle: "Boşta",
      waiting: "Bekleniyor",
      devices: (count: number) => `${count} cihaz`,
    },
    you: "Sen",
    relay: "Aktarıcı",
    direct: (count: number) => `Doğrudan ${count}`,
    relayed: (count: number) => `Aktarıcı ${count}`,
    more: (count: number) => `+${count} daha`,
    waiting: "Eşler bekleniyor",
    pathDirect: "doğrudan",
    pathRelayed: "aktarıcı üzerinden",
    pathConnecting: "bağlanıyor",
    pathOnline: "çevrimiçi, canlı bağlantı yok",
    yourDevice: "senin cihazın",
  },
  portal: {
    kicker: ["Aktarıcı sıçraması", "Atlama 01", "Eşten eşe"],
    from: "Nereden",
    to: "Nereye",
    node: (index: string) => `Düğüm ${index}`,
    members: (count: number) => `${count} üye`,
    log: "Kayıt",
    route: "Rota",
    local: "Yerel",
    open: "Açık",
    peerToPeer: "Eşten eşe",
    ok: "Tamam",
    resolving: "{name} çözülüyor",
    tape: (from: string, to: string) =>
      `Aktarıcı sıçraması ▸ ${from} → ${to} ▸ Atlama 01 ▸ `,
  },
  home: {
    node: "Düğüm",
    home: "Ev",
  },
};
