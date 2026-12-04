// tr mirror of ../en/community.ts (see that file's own doc).

import type { CommunityError } from "../../../bridge/communityCatalogBridge";
import type { MessageCatalog } from "../../types";

export const communityMessages: MessageCatalog["community"] = {
  relaysTitle: "Topluluk aktarma sunucuları",
  relaysDescription: "Başkalarının işlettiği aktarma sunucuları. Mesajlarını okuyamazlar ama IP adresini ve ne zaman bağlandığını görürler.",
  mailboxesTitle: "Topluluk posta kutuları",
  mailboxesDescription: "Başkalarının işlettiği posta kutuları. Mesajlarını okuyamazlar ama şifreli çevrimdışı postanı tutar ve cihazlarının ne zaman bağlandığını görürler.",
  useRelay: "Bu sunucuyu kullan",
  useMailbox: "Bu posta kutusunu kullan",
  inUse: "Kullanımda",
  noLongerListed: "Artık listede değil",
  noLongerListedNote: "Topluluk listesi bunu çıkardı. Sen değiştirene kadar seçili kalır.",
  refresh: "Listeyi yenile",
  refreshing: "Yenileniyor...",
  updated: (time: string) => `Liste tarihi: ${time}`,
  empty: "Henüz topluluk listesi yok.",
  loadFailed: "Topluluk listesi okunamadı.",
  privacyBlocked: "Gizlilik modunda kullanılamaz: liste doğrudan GitHub'dan gelir ve GitHub IP adresini görür, bu yüzden gizlilik modu listeyi hiç indirmez. Kayıtlı liste yine görünür; yenilemek için gizlilik modunu kapat. Ölçümler de kapalı.",
  latencyChecking: "Ölçülüyor...",
  latency: (ms: string) => `${ms} ms`,
  latencyDown: "Yanıt yok",
  operator: (name: string) => `İşleten: ${name}`,
  contact: "İletişim",
  access: { public: "Herkese açık kayıt", private: "Yalnızca davetle" },
  relayLimit: "En fazla üç sunucu. Önce birinin işaretini kaldır.",
  saveHint: "İşaretlediğin sunucular kaydedince devreye girer. Yanıt vermezlerse varsayılan sunucular devralır.",
  check: "Ölç",
  checkAll: "Hepsini ölç",
  checksOff: "Ölçüm sunucuya doğrudan bağlanır; bu yüzden gizlilik modunda ve yerel ağda kapalı.",
  error: (code: CommunityError): string => {
    switch (code) {
      case "offline":
        return "Liste yenilenemedi; kayıtlı liste görünüyor.";
      case "too_large":
        return "Yeni liste çok büyüktü; kayıtlı liste görünüyor.";
      case "bad_signature":
        return "Yeni liste Yappers imzalı değildi; kayıtlı liste görünüyor.";
      case "invalid":
        return "Yeni liste bozuktu; kayıtlı liste görünüyor.";
      case "needs_newer_app":
        return "Yeni liste daha yeni bir Yappers istiyor. Görmek için güncelle.";
      case "expired":
        return "Yeni listenin süresi dolmuş; kayıtlı liste görünüyor.";
      case "stale":
        return "Yeni liste kayıtlı olandan eskiydi; kayıtlı liste görünüyor.";
    }
  },
};
