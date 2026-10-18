// Turkish catalog mirror of ../en/experienceNight.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const experienceNightMessages: MessageCatalog["experienceNight"] = {
  spaceCard: {
    e2ee: "Uçtan uca şifreli",
  },
  channelStart: {
    title: (channelName: string) => `#${channelName} kanalının başlangıcı`,
    e2ee: "Buradaki her mesaj cihazlar arasında eşitlenir ve hep uçtan uca şifreli kalır.",
  },
  peek: {
    travel: "Git",
  },
  service: {
    title: {
      good: "Hizmet normal",
      delays: "Gecikmeler",
      suspended: "Hizmet durdu",
    },
    detail: {
      ready: "Ağ bu cihazda çalışıyor.",
      storage: "Dosya deposunda sorun var. Buradaki mesajlar ve dosyalar okunabilir.",
      starting: "Ağ bu cihazda başlıyor.",
      waiting_for_account: "Ağ, bu cihazda hesap açılınca başlar.",
      unconfigured: "Ağ bu cihazda kurulmadı.",
      stopped: "Ağ bu cihazda durdu.",
      error: "Ağ bu cihazda bir hata bildirdi.",
    },
  },
  linkMap: {
    you: "Sen",
    pathDirect: "doğrudan",
    pathRelayed: "sunucu üzerinden",
    pathConnecting: "bağlanıyor",
    pathOnline: "çevrimiçi, canlı bağlantı yok",
    yourDevice: "senin cihazın",
  },
  portal: {
    kicker: "Varış",
    members: (count: number) => `${count} üye`,
    channels: (count: number) => `${count} kanal`,
  },
};
