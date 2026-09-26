// Turkish catalog mirror of ../en/experienceNight.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const experienceNightMessages: MessageCatalog["experienceNight"] = {
  spaceCard: {
    e2ee: "Uçtan uca şifreli",
  },
  channelStart: {
    title: (channelName: string) => `#${channelName} kanalının başlangıcı`,
    e2ee: "Buradaki her mesaj eşler arasında eşitlenir ve kimse çevrimiçi olmasa bile uçtan uca şifreli kalır.",
  },
  peek: {
    travel: "Gitmek için tıkla",
  },
  service: {
    title: {
      good: "Hizmet normal",
      delays: "Gecikmeler",
      suspended: "Hizmet durdu",
    },
    detail: {
      ready: "Ağ bu cihazda çalışıyor.",
      storage: "İçerik deposunun bakıma ihtiyacı var. Buradaki mesajlar ve dosyalar okunabilir kalır.",
      starting: "Ağ bu cihazda başlıyor.",
      waiting_for_account: "Ağ, bu cihazın bir hesabı olunca başlar.",
      unconfigured: "Ağ bu cihazda kurulmadı.",
      stopped: "Ağ bu cihazda durdu.",
      error: "Ağ bu cihazda bir hata bildirdi.",
    },
  },
  linkMap: {
    you: "Sen",
    path: {
      direct: "doğrudan",
      relayed: "aktarmalı",
      connecting: "bağlanıyor",
    },
    person: (name: string, path: string) => `${name}, ${path}`,
  },
  portal: {
    kicker: "Varış",
    members: (count: number) => `${count} üye`,
    channels: (count: number) => `${count} kanal`,
  },
};
