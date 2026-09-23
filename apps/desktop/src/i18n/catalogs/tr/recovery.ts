import type { MessageCatalog } from "../../types";

export const recoveryMessages: MessageCatalog["recovery"] = {
  accountRequired: "Hesap kurtarma gerekli",
  accountDetail:
    "Hub, mevcut yerel durumdan normal hesap işlemlerini yetkilendiremiyor.",
  normalActionsBlocked:
    "Arka uç hazır bir hesap bildirene kadar normal hesap işlemleri kullanılamaz durumda kalır.",
  refresh: "Hesap durumunu yenile",
  refreshFailed: "Hesap durumu yenilenemedi.",
};
