import type { MessageCatalog } from "../../types";

export const recoveryMessages: MessageCatalog["recovery"] = {
  startupSchemaTitle: "Bu sürüm verilerini açamıyor",
  startupStoreTitle: "Yerel veriler okunamadı",
  startupBackendTitle: "Hub'ın hizmeti yanıt vermiyor",
  accountRequired: "Bu cihazın kurtarılması gerekiyor",
  accountDetail: "Hub, bu cihazın geçerli durumundan normal hesap işlemlerini yetkilendiremiyor.",
  normalActionsBlocked:
    "Hesap hazır olduğunu bildirene kadar mesajlar, Space'ler ve cihaz değişiklikleri kullanılamaz.",
  refresh: "Yenile",
  refreshFailed: "Hesap durumu yenilenemedi.",
};
