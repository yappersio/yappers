// Turkish catalog mirror of ../en/experienceNight.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const experienceNightMessages: MessageCatalog["experienceNight"] = {
  peek: {
    travel: "Gitmek için tıkla",
  },
  service: {
    title: {
      good: "Bağlantı stabil",
      delays: "Bağlantı yavaş",
      suspended: "Bağlantı yok",
    },
    detail: {
      ready: "Bağlantı sorunsuz çalışıyor.",
      storage: "Depolamada sorun var; buradakiler okunabilir.",
      starting: "Bağlanıyor…",
      waiting_for_account: "Hesabın açılınca bağlanır.",
      unconfigured: "Bağlantı kurulmadı.",
      stopped: "Bağlantı durdu.",
      error: "Bağlantıda bir hata oldu.",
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
