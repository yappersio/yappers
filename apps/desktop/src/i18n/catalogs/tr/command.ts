import type {
  ActivityItemSnapshot,
  ContentProviderActivitySnapshot,
  DeviceSnapshot,
} from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

export const commandMessages: MessageCatalog["command"] = {
  label: "Komut paleti",
  placeholder: "Space'leri, kişileri, yerleri ve ayarları ara",
  closeHint: "Esc ile kapat",
  clearRecents: "Geçmişi temizle",
  empty: (query: string) => `"${query}" için eşleşme yok`,
  emptyQuery: "Son kullanılanlar ve öneriler",
  groups: {
    actions: "Eylemler",
    spaces: "Space'ler",
    channels: "Kanallar",
    people: "Kişiler",
    messages: "Konuşmalar",
    places: "Yerler",
    appearance: "Deneyimler",
    devices: "Cihazlar",
    activity: "Ağ etkinliği",
    settings: "Ayarlar",
  },
  places: {
    home: ["Ana Sayfa", "Ana sayfanı aç", "pano"],
    people: ["Kişiler", "Kişilerini aç", "arkadaşlar", "rehber"],
    messages: ["Mesajlar", "Doğrudan mesajları aç", "konuşmalar"],
    devices: ["Cihazlar", "Cihazları ve yetkiyi aç", "güvenlik"],
    activity: ["Etkinlik", "Ağ etkinliğini aç", "iletim"],
    settings: ["Ayarlar", "Hesap ve cihaz ayarlarını aç", "tercihler"],
  },
  settings: {
    profile: ["Profil", "Adın, hakkında ve durumun", "görünen ad"],
    privacy: ["Gizlilik", "Kimlik ve gizlilik açıklamaları", "kimlik"],
    appearance: ["Görünüm", "Deneyim, şema ve hareket", "tema", "deneyim", "hareket"],
    language: ["Dil", "Hub'ın konuştuğu dil", "yerel ayar", "türkçe", "ingilizce"],
    voice: ["Ses", "Cihazlar, bas-konuş ve seviyeler", "mikrofon", "ses"],
    notifications: [
      "Bildirimler",
      "Sesler, uyarılar ve Rahatsız Etme",
      "sesler",
      "sessize al",
      "uyarı",
      "rozet",
    ],
    mailbox: ["Posta kutusu", "Sen yokken mesajların beklediği yer", "çevrimdışı"],
    contribution: ["İçerik katkısı", "Yerel katkı ilkesi", "depolama"],
    network: ["Aktarma sunucuları", "Bağlantılarını taşıyan aktarma sunucuları", "ağ", "aktarma"],
    devices: ["Cihazlar", "Bu hesabın cihazları", "yönetici"],
    about: ["Hakkında", "Sürümler ve yerel tanılama", "şema", "tanılama"],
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
    shortcuts: ["Klavye kısayolları", "Hub'ın yanıt verdiği her tuş", "tuşlar", "kısayol"],
  },
  personSubtitle: "Profil",
  conversationSubtitle: "Konuşma",
  deviceSubtitle: (device: DeviceSnapshot) =>
    `${device.isLocal ? "Bu cihaz" : "Hesap cihazı"} · ${device.status}`,
  activitySubtitle: (item: ActivityItemSnapshot) =>
    `${item.direction} · ${item.state} · ${item.contentType}`,
  providerActivityTitle: "Yüklenen sağlayıcı etkinliği",
  providerActivitySubtitle: (item: ContentProviderActivitySnapshot) =>
    `${item.direction} · ${item.outcome}`,
  spaceSubtitle: "Space",
  channelSubtitle: (spaceName: string) => `${spaceName} içinde kanal`,
  voice: {
    join: (channel: string) => `${channel} kanalına katıl`,
    joinSubtitle: (spaceName: string) => `${spaceName} içinde ses kanalı`,
    leave: "Sesten ayrıl",
    mute: "Sesini kapat",
    unmute: "Sesini aç",
    sessionSubtitle: "Ses",
    keywords: ["ses", "arama", "konuşma"],
  },
  appearance: {
    switchTo: (experience: string) => `${experience} deneyimine geç`,
    subtitle: "Deneyim",
    keywords: ["tema", "görünüm", "deneyim"],
  },
};
