import { useI18n } from "../i18n/I18nProvider";

const mobileCopy = {
  en: {
    back: "Back", close: "Close", menu: "Channels", members: "Members", more: "More actions", home: "Home",
    tabs: { people: "People", chats: "Chats", spaces: "Spaces", settings: "Settings" },
    spaceActions: "Create or join a Space", searchSpaces: "Search Spaces", noMatchingSpaces: "No matching Spaces",
    attachments: "Add to message", photos: "Photos", files: "Files", camera: "Camera", busy: "Working",
  },
  tr: {
    back: "Geri", close: "Kapat", menu: "Kanallar", members: "Üyeler", more: "Diğer işlemler", home: "Ana sayfa",
    tabs: { people: "Kişiler", chats: "Sohbetler", spaces: "Spaces", settings: "Ayarlar" },
    spaceActions: "Space oluştur veya katıl", searchSpaces: "Space ara", noMatchingSpaces: "Eşleşen Space yok",
    attachments: "Mesaja ekle", photos: "Fotoğraflar", files: "Dosyalar", camera: "Kamera", busy: "İşlem sürüyor",
  },
} as const;

export function useMobileCopy() {
  const { locale } = useI18n();
  return mobileCopy[locale];
}
