import { commandErrorMessage } from "../../commandErrors";
import type { ActivityItemSnapshot, AppSnapshot } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

export const homeMessages: MessageCatalog["home"] = {
  title: "Ana sayfa",
  contextTitle: "Ağ",
  spacesSectionTitle: "Space'ler",
  peopleSectionTitle: "Kişiler",
  showAllSpaces: "Tümünü göster",
  showAllPeople: "Tümünü göster",
  noSpacesYet: "Henüz Space yok.",
  noPeopleYet: "Henüz kişi yok.",
  syncingSpaceName: "Eşitlenen Space",
  syncingSpaceConnecting: "Eşitleniyor…",
  syncingSpaceNoPeer: "Bir üyeye ulaşılması bekleniyor",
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
  allDevices: "Tüm cihazlar",
  voicePeople: "Odadakiler",
  voicePeopleMore: (count: number) => `+${count}`,
  voiceGoToRoom: "Odaya git",
  unreadSpacesTitle: "Space'lerde okunmamış",
  unreadSpacesAll: "Tümünü göster",
  unreadSpacesMoreChannels: (count: number) => `+${count}`,
  unreadMentionsLabel: (count: string) => `${count} okunmamış bahsetme`,
  unreadMentionsPartial: "Bazı bahsetmeler görünmeyebilir",
  unreadSpaceLabel: (space: string, count: string, channel: string) =>
    `${space}: ${count} okunmamış. #${channel} kanalını aç`,
  moreDevices: (count: number) => `+${count} daha`,
  recentActivityTitle: "Son etkinlik",
  recentActivityLoading: "Son etkinlik yükleniyor…",
  recentActivityEmpty: "Son etkinlik yok.",
  recentActivityFailed: (_code: string) => commandErrorMessage("tr", _code, "home.recentActivityFailed"),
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
        return "Başarısız";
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
        return "Ağ çalışıyor";
      case "starting":
        return "Ağ başlatılıyor";
      case "waiting_for_account":
        return "Ağ hesap bekliyor";
      case "unconfigured":
        return "Ağ kurulmadı";
      case "error":
        return "Ağda sorun var";
      case "stopped":
        return "Ağ durdu";
    }
  },
  attention: "Bakman gerekenler",
  attentionEmpty: "Bakman gereken bir şey yok.",
  reviewAction: "İncele",
  settingsAction: "Ayarlar",
  viewActivityAction: "Etkinliği göster",
  retryAction: "Tekrar dene",
  pendingRelationships: (count: string) => `${count} bekleyen istek`,
  pendingRelationshipsDetail: "Kişiler'de kabul et ya da yok say.",
  contentStorageDegraded: "Dosya deposunda sorun var.",
  contentStorageDegradedDetail: "Ayarlar'dan yer aç ya da sınırları değiştir.",
  refreshFailed: (_code: string) => commandErrorMessage("tr", _code, "home.refreshFailed"),
  refreshFailedDetail: "Yenilenene kadar buradaki bazı bilgiler eski olabilir.",
};
