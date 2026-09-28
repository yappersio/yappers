import type { ActivityItemSnapshot, AppSnapshot } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

export const homeMessages: MessageCatalog["home"] = {
  title: "Ana Sayfa",
  contextTitle: "Ağ",
  spacesSectionTitle: "Space'ler",
  peopleSectionTitle: "Kişiler",
  showAllSpaces: "Tümünü göster",
  showAllPeople: "Tümünü göster",
  noSpacesYet: "Henüz Space yok.",
  noPeopleYet: "Henüz kişi yok.",
  syncingSpaceName: "Senkronize olan Space",
  syncingSpaceConnecting: "Senkronize ediliyor…",
  syncingSpaceNoPeer: "Bir üyenin ulaşılabilir olması bekleniyor",
  spaceUnreadCount: (count: number) => `${count} okunmamış`,
  setUpProfileTitle: "Profilini oluştur",
  greetingLead: (period: "morning" | "afternoon" | "evening" | "night"): string => {
    switch (period) {
      case "morning":
        return "Günaydın,";
      case "afternoon":
        return "İyi günler,";
      case "evening":
        return "İyi akşamlar,";
      case "night":
        return "İyi geceler,";
    }
  },
  devicesTitle: "Cihazların",
  devicesCount: (count: number) => `${count} cihaz`,
  pairDeviceHint: "Hub'ı başka bir bilgisayarda da kullan: onu bu cihazla eşleştir.",
  allDevices: "Tüm cihazlar",
  voicePeople: "Odadakiler",
  voicePeopleMore: (count: number) => `+${count}`,
  voiceGoToRoom: "Odaya git",
  unreadSpacesTitle: "Space'lerde okunmamış",
  unreadSpacesAll: "Tümünü gör",
  unreadSpacesMoreChannels: (count: number) => `+${count}`,
  unreadSpaceLabel: (space: string, count: string, channel: string) =>
    `${space}: ${count} okunmamış. #${channel} kanalını aç`,
  openDeviceDetails: (name: string, generation: number) =>
    `${name} için ayrıntıları aç, ${generation}. nesil`,
  moreDevices: (count: number) => `+${count} daha`,
  recentActivityTitle: "Son etkinlik",
  recentActivityLoading: "Son etkinlik yükleniyor…",
  recentActivityEmpty: "Son etkinlik yok.",
  recentActivityFailed: (code: string) => `Son etkinlik yüklenemedi. Tanı kodu: ${code}`,
  activityState: (state: ActivityItemSnapshot["state"]): string => {
    switch (state) {
      case "sent":
        return "Gönderildi";
      case "pending":
        return "Beklemede";
      case "retrying":
        return "Tekrar deneniyor";
      case "received":
        return "Alındı";
      case "failed":
        return "Başarısız oldu";
      case "expired":
        return "Süresi doldu";
      case "unavailable":
        return "Kullanılamıyor";
      case "ignored":
        return "Yok sayıldı";
      case "blocked":
        return "Engellendi";
    }
  },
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
  networkMeaning:
    "Çalışma zamanı durumu, eşin çevrimiçi olduğunu veya iletimin tamamlandığını kanıtlamaz.",
  attention: "İlgi bekliyor",
  attentionEmpty: "İlgi bekleyen bir şey yok.",
  reviewAction: "İncele",
  settingsAction: "Ayarlar",
  viewActivityAction: "Etkinliği göster",
  retryAction: "Tekrar dene",
  pendingRelationships: (count: string) => `${count} bekleyen ilişki kaydı`,
  pendingRelationshipsDetail: "Kişiler'de kabul et veya yok say.",
  contentStorageDegraded: "İçerik deposu bakım gerektiriyor.",
  contentStorageDegradedDetail: "Ayarlar'dan yer aç veya sınırları değiştir.",
  refreshFailed: (code: string) => `Asıl durum yenilenemedi. Tanı kodu: ${code}`,
  refreshFailedDetail: "Bu başarılı olana kadar buradaki bazı bilgiler güncel olmayabilir.",
};
