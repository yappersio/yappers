import type { AppSnapshot } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

export const homeMessages: MessageCatalog["home"] = {
  title: "Ana Sayfa",
  deviceGovernance: "Yönetilen hesap cihazları",
  deviceIdentity: (id: string, generation: number) =>
    `${id}, ${generation}. nesil`,
  networkMeaning:
    "Çalışma zamanı durumu, eşin çevrimiçi olduğunu veya iletimin tamamlandığını kanıtlamaz.",
  networkState: (
    state: AppSnapshot["backend"]["network"]["state"],
  ): string => {
    switch (state) {
      case "ready":
        return "Ağ çalışma zamanı çalışıyor";
      case "starting":
        return "Ağ çalışma zamanı başlatılıyor";
      case "waiting_for_account":
        return "Ağ çalışma zamanı bir hesap bekliyor";
      case "unconfigured":
        return "Ağ çalışma zamanı yapılandırılmamış";
      case "error":
        return "Ağ çalışma zamanı bir hata bildirdi";
      case "stopped":
        return "Ağ çalışma zamanı durduruldu";
    }
  },
  attention: "İlgi bekliyor",
  pendingRelationships: (count: string) => `${count} bekleyen ilişki kaydı`,
  contentStorageDegraded: "İçerik deposu bakım gerektiriyor.",
  refreshing: "Asıl durum yenileniyor.",
  refreshFailed: (code: string) =>
    `Asıl durum yenilenemedi. Tanı kodu: ${code}`,
};
