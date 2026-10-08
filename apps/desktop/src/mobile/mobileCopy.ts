import { useI18n } from "../i18n/I18nProvider";

const mobileCopy = {
  en: {
    back: "Back", close: "Close", menu: "Channels", members: "Members", you: "You", more: "More actions",
    attachments: "Add to message", photos: "Photos", files: "Files", camera: "Camera", busy: "Working",
    youActions: "Profile and account", statusEmpty: "Add a short profile status",
    friendsDetail: "Friends, requests and blocked people", settingsDetail: "Account, appearance and device settings",
    advancedModerationDesktop: "Advanced moderation is available on desktop in mobile v1. Manage roles, remove members and ban from their mobile controls.",
  },
  tr: {
    back: "Geri", close: "Kapat", menu: "Kanallar", members: "Üyeler", you: "Sen", more: "Diğer işlemler",
    attachments: "Mesaja ekle", photos: "Fotoğraflar", files: "Dosyalar", camera: "Kamera", busy: "İşlem sürüyor",
    youActions: "Profil ve hesap", statusEmpty: "Kısa bir profil durumu ekle",
    friendsDetail: "Arkadaşlar, istekler ve engellenen kişiler", settingsDetail: "Hesap, görünüm ve cihaz ayarları",
    advancedModerationDesktop: "Mobil v1 için ileri moderasyon masaüstünde kullanılabilir. Rolleri yönetme, üyeleri çıkarma ve yasaklama mobil kontrollerden kullanılabilir.",
  },
} as const;

export function useMobileCopy() {
  const { locale } = useI18n();
  return mobileCopy[locale];
}
