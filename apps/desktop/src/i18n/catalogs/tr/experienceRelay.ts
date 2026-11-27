// Turkish catalog mirror of ../en/experienceRelay.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const experienceRelayMessages: MessageCatalog["experienceRelay"] = {
  doors: {
    head: "Space'ler",
    tag: "Herkes [doğrudan] bağlanır",
    create: "Yeni",
    join: "Katıl",
    build: (version: string) => `Sürüm ${version}`,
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
    relay: "Sunucu",
    direct: (count: number) => `Doğrudan ${count}`,
    relayed: (count: number) => `Sunucu ${count}`,
    more: (count: number) => `+${count} daha`,
    waiting: "Kişiler bekleniyor",
    pathDirect: "doğrudan",
    pathRelayed: "sunucu üzerinden",
    pathConnecting: "bağlanıyor",
    pathOnline: "çevrimiçi, canlı bağlantı yok",
    yourDevice: "senin cihazın",
  },
  portal: {
    kicker: ["Sunucu atlaması", "Atlama 01"],
    /** The caption under the route line; the local variant for a route on this device. */
    caption: {
      peerToPeer: "Eşten eşe · şifreli",
      local: "Yerel · şifreli",
    },
    resolving: "{name} çözülüyor",
    tape: (from: string, to: string) =>
      `Sunucu atlaması ▸ ${from} → ${to} ▸ Atlama 01 ▸ `,
  },
  home: {
    node: "Düğüm",
    home: "Ev",
  },
};
