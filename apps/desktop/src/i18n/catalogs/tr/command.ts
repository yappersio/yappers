import type {
  ActivityItemSnapshot,
  ContentProviderActivitySnapshot,
  DeviceSnapshot,
} from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

export const commandMessages: MessageCatalog["command"] = {
  label: "Komut Merceği",
  placeholder: "Yerleri, kişileri ve yerel etkinliği bul",
  shortcut: "Ctrl+K",
  closeHint: "Esc ile kapat",
  clearRecents: "Son yerleri temizle",
  empty: (query: string) => `Hub'ında "${query}" ile eşleşen bir şey yok.`,
  emptyQuery: "Yerel hedefler ve son yerler",
  groups: {
    actions: "Eylemler",
    people: "Kişiler",
    messages: "Konuşmalar",
    devices: "Cihazlar",
    activity: "Ağ Etkinliği",
    places: "Yerler",
    settings: "Ayarlar",
  },
  places: {
    home: ["Ana Sayfa", "Ana sayfanı aç", "pano"],
    people: ["Kişiler", "Yerel ilişkilerini aç", "arkadaşlar", "rehber"],
    messages: ["Mesajlar", "Klasik Mesajları aç", "konuşmalar"],
    devices: ["Cihazlar", "Cihazları ve yetkiyi aç", "güvenlik"],
    activity: ["Ağ Etkinliği", "Yüklenen iletim etkinliğini aç", "iletim"],
    settings: ["Ayarlar", "Hesap ve cihaz ayarlarını aç", "tercihler"],
  },
  settings: {
    general: ["Genel", "Genel ayarları aç", "dil"],
    profile: ["Profil", "Hesap profili ayarlarını aç", "görünen ad"],
    appearance: [
      "Görünüm ve hareket",
      "Yerel görünüm ayarlarını aç",
      "tema",
      "yoğunluk",
    ],
    privacy: ["Kimlik ve gizlilik", "Gizlilik açıklamalarını aç", "kimlik"],
    contribution: ["İçerik katkısı", "Yerel katkı ilkesini aç", "depolama"],
    desktop: [
      "Masaüstü davranışı",
      "Masaüstü yaşam döngüsü ayarlarını aç",
      "sistem tepsisi",
    ],
    devices: ["Cihazlar ve yetki", "Cihaz ayarlarını aç", "yönetici"],
    about: ["Hakkında ve tanılama", "Yerel tanılamayı aç", "şema"],
  },
  actions: {
    addPerson: [
      "Kişi ekle",
      "İncelemek için kişi ekleme ekranını aç",
      "arkadaş",
    ],
    addPersonCode: [
      "Bu arkadaş koduyla ekle",
      "İstek göndermeden önce kodu incele",
      "arkadaş",
      "kod",
    ],
    resumeBackup: ["Yedeklemeye devam et", "Gerekli yedek onayına dön", "yedek"],
    recovery: ["Kurtarma", "Hesap kurtarmaya dön", "geri yükle"],
  },
  personSubtitle: "Kabul edilmiş kişi",
  conversationSubtitle: "Klasik Mesajlar",
  deviceSubtitle: (device: DeviceSnapshot) =>
    `${device.isLocal ? "Bu cihaz" : "Hesap cihazı"} · ${device.status}`,
  activitySubtitle: (item: ActivityItemSnapshot) =>
    `${item.direction} · ${item.state} · ${item.contentType}`,
  providerActivityTitle: "Yüklenen sağlayıcı etkinliği",
  providerActivitySubtitle: (item: ContentProviderActivitySnapshot) =>
    `${item.direction} · ${item.outcome}`,
  selected: "Seçili",
};
