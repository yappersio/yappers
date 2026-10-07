import { useI18n } from "../i18n/I18nProvider";

const mobileCopy = {
  en: {
    back: "Back", close: "Close", menu: "Channels", members: "Members", you: "You",
    attachments: "Add to message", photos: "Photos", files: "Files", camera: "Camera", busy: "Working",
  },
  tr: {
    back: "Geri", close: "Kapat", menu: "Kanallar", members: "Üyeler", you: "Sen",
    attachments: "Mesaja ekle", photos: "Fotoğraflar", files: "Dosyalar", camera: "Kamera", busy: "İşlem sürüyor",
  },
} as const;

export function useMobileCopy() {
  const { locale } = useI18n();
  return mobileCopy[locale];
}
