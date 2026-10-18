import { useI18n } from "../i18n/I18nProvider";

const mobileCopy = {
  en: {
    back: "Back", close: "Close", menu: "Channels", members: "Members", more: "More actions", home: "Home",
    tabs: { people: "People", chats: "Chats", spaces: "Spaces", settings: "Settings" },
    spaceActions: "Create or join a Space",
    attachments: "Add to message", photos: "Photos", files: "Files", camera: "Camera", busy: "Working",
    advancedModerationDesktop: "Advanced moderation is available on desktop in mobile v1. Manage roles, remove members and ban from their mobile controls.",
  },
  tr: {
    back: "Geri", close: "Kapat", menu: "Kanallar", members: "Üyeler", more: "Diğer işlemler", home: "Ana sayfa",
    tabs: { people: "Kişiler", chats: "Sohbetler", spaces: "Spaces", settings: "Ayarlar" },
    spaceActions: "Space oluştur veya katıl",
    attachments: "Mesaja ekle", photos: "Fotoğraflar", files: "Dosyalar", camera: "Kamera", busy: "İşlem sürüyor",
    advancedModerationDesktop: "Mobil v1 için ileri moderasyon masaüstünde kullanılabilir. Rolleri yönetme, üyeleri çıkarma ve yasaklama mobil kontrollerden kullanılabilir.",
  },
} as const;

export function useMobileCopy() {
  const { locale } = useI18n();
  return mobileCopy[locale];
}
